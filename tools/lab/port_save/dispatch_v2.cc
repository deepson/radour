// SPDX-License-Identifier: GPL-3.0-or-later
// Drive real BackendPort notifications on two control threads. No waits in Dummy callbacks.
#include "common.h"
#include "ardour/audioengine.h"
#include "ardour/audio_backend.h"
#include "ardour/audio_port.h"
#include "ardour/port_engine_shared.h"
#include <chrono>
#include <condition_variable>
#include <cstdlib>
#include <iostream>
#include <mutex>
#include <thread>

using namespace std;
using namespace ARDOUR;

static void check (bool ok, const char* message) {
    if (!ok) {
        cerr << "probe: " << message << endl;
        std::_Exit (2);
    }
}

// This separate event source has no audio callback. Its two transient BackendPorts
// use the names of registered Dummy ports, so normal PortManager lookup and both
// real Port cache slots participate. Do not feed fake events to Dummy's own queue.
struct TestEmitter final : PortEngineSharedImpl {
    struct Endpoint final : BackendPort {
        Endpoint (TestEmitter& s, const string& n, PortFlags f) : BackendPort (s, n, f) {}
        DataType type () const override { return DataType::AUDIO; }
        void* get_buffer (pframes_t) override { return nullptr; }
    };
    explicit TestEmitter (PortManager& m) : PortEngineSharedImpl (m, "Probe") {}
    BackendPort* port_factory (const string&, DataType, PortFlags) override { return nullptr; }
    void cancelled (PortManager& m, const string& a, const string& b) {
        BackendPortPtr out (new Endpoint (*this, a, IsOutput));
        BackendPortPtr in (new Endpoint (*this, b, IsInput));
        check (!out->connect (in, out) && !out->disconnect (in, out), "enqueue");
        pthread_mutex_lock (&_port_callback_mutex);
        check (_port_connection_queue.size () == 2, "queue lost edits");
        process_connection_queue_locked (m);
        check (_port_connection_queue.empty (), "delivery left entries");
        pthread_mutex_unlock (&_port_callback_mutex);
    }
    static size_t after_join (PortEngineSharedImpl& b) {
        // A pointer to the protected base member, no downcast of the Dummy backend.
        return (b.* &TestEmitter::_port_connection_queue).size ();
    }
};

struct Pair {
    shared_ptr<Port> out, in;
    string a, b;
    Pair (AudioEngine& e, const string& name) {
        PBD::Mutex::Lock lock (e.process_lock ());
        out = e.register_output_port (DataType::AUDIO, name + "/out");
        in = e.register_input_port (DataType::AUDIO, name + "/in");
        check (out && in, "register");
        a = e.make_port_name_non_relative (out->name ());
        b = e.make_port_name_non_relative (in->name ());
    }
    bool cached (bool expected) const {
        auto exact = [=] (const shared_ptr<Port>& p, const string& peer) {
            unique_ptr<XMLNode> node (&p->get_state ());
            auto items = node->children ("Connection");
            string value;
            return expected ? items.size () == 1 && items.front ()->get_property ("other", value)
                   && value == peer : items.empty ();
        };
        return exact (out, in->name ()) && exact (in, out->name ());
    }
};

struct Gate {
    mutex m;
    condition_variable cv;
    unsigned phase = 0;
    void step (unsigned next) {
        unique_lock<mutex> lock (m);
        check (phase + 1 == next, "interleave order");
        phase = next;
        cv.notify_all ();
    }
    void wait (unsigned wanted) {
        unique_lock<mutex> lock (m);
        check (cv.wait_for (lock, chrono::seconds (3), [&] { return phase == wanted; }), "interleave timeout");
    }
};

static void interleave (AudioEngine& e, bool nested) {
    Pair a (e, "Queued"), b (e, "Parallel"), c (e, "Nested");
    TestEmitter source (e);
    Gate gate;
    unsigned first = 0, second = 0, a_off = 0, b_off = 0;
    unsigned a_on_mask = 0, a_off_mask = 0, b_on_mask = 0, b_off_mask = 0;
    PBD::ScopedConnectionList signals;
    // We don't assume which end will be visited first. The second A endpoint
    // MUST run while the independent B callback is still on the other stack.
    auto endpoint = [] (const Pair& p, auto self, auto peer) -> unsigned {
        if (self == p.out && peer == p.in) return 1;
        check (self == p.in && peer == p.out, "wrong peer");
        return 2;
    };
    auto left = [&] (auto self, auto peer, bool on) {
        check (!e.in_process_thread (), "unexpected queued RT callback");
        (on ? a_on_mask : a_off_mask) |= endpoint (a, self, peer);
        if (!on) { check (first == 2, "early A-"); ++a_off; return; }
        if (++first == 1) {
            check (a.cached (false), "first stale write");
            if (nested) {
                e.connect_callback (c.a, c.b, true);
                check (c.cached (true), "nested callback inherited stale flag");
                e.connect_callback (c.a, c.b, false);
                check (c.cached (false), "nested disconnect");
            }
            gate.step (1);
            gate.wait (2);
        } else {
            check (a.cached (false), "second stale write during parallel callback");
            gate.step (3);
            gate.wait (4);
        }
    };
    auto right = [&] (auto self, auto peer, bool on) {
        check (!e.in_process_thread (), "unexpected direct RT callback");
        (on ? b_on_mask : b_off_mask) |= endpoint (b, self, peer);
        if (!on) { check (second == 2, "early B-"); ++b_off; return; }
        if (++second == 1) {
            gate.step (2);
            gate.wait (3);
        }
    };
    for (auto p : {a.out, a.in}) p->ConnectedOrDisconnected.connect_same_thread (signals, left);
    for (auto p : {b.out, b.in}) p->ConnectedOrDisconnected.connect_same_thread (signals, right);
    thread queued ([&] { source.cancelled (e, a.a, a.b); });
    gate.wait (1);
    e.connect_callback (b.a, b.b, true);
    check (b.cached (true), "parallel callback inherited stale flag");
    e.connect_callback (b.a, b.b, false);
    check (b.cached (false), "parallel disconnect");
    gate.step (4);
    queued.join ();
    check (first == 2 && second == 2 && a_off == 2 && b_off == 2 &&
           a_on_mask == 3 && a_off_mask == 3 && b_on_mask == 3 && b_off_mask == 3 &&
           a.cached (false) && b.cached (false) && c.cached (false), "callback order/count");
    cout << "PASS queued(A1), " << (nested ? "nested(C+ C-), " : "")
         << "direct(B1), queued(A2), direct(B2 B-), queued(A-)" << endl;
}

int main (int argc, char** argv) {
    if (argc != 2) return 2;
    SessionUtils::init ();
    auto e = AudioEngine::create ();
    auto backend = e->set_backend ("None (Dummy)", "Unit-Test", "");
    check (!!backend, "Dummy");
    auto* shared = dynamic_cast<PortEngineSharedImpl*> (backend.get ());
    check (shared && !e->set_sample_rate (48000) && !e->set_buffer_size (4096) && !e->start (), "start");
    if (string (argv[1]) != "stop") interleave (*e, string (argv[1]) == "interleave");
    {
        Pair p (*e, "Stop");
        {
            PBD::Mutex::Lock lock (e->process_lock ());
            check (!p.out->connect (p.in.get ()) && p.out->connected_to (p.in.get ()), "live at stop");
        }
        // Dummy joins its process thread BEFORE unregister_ports generates a
        // disconnect for the live edge. Even this last event must be reclaimed.
        check (!e->stop () && !e->running (), "stop");
        auto count = TestEmitter::after_join (*shared);
        cout << "POST_STOP queue=" << count << endl;
        check (!count, "stopped Dummy retained events");
    }
    e->remove_session ();
    backend.reset ();
    SessionUtils::cleanup ();
    cout << "PASS stopped queue empty before restart/destruction" << endl;
}
