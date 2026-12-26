// SPDX-License-Identifier: GPL-3.0-or-later
// Same process, same Dummy backend, reused names. Only the control thread polls or saves.
#include "common.h"
#include "ardour/audio_port.h"
#include "ardour/audioengine.h"
#include "ardour/internal_send.h"
#include "ardour/rc_configuration.h"
#include "ardour/route.h"
#include <atomic>
#include <glibmm/miscutils.h>
#include <iostream>

using namespace std;
using namespace ARDOUR;

static void check (bool ok, const char* message) {
    if (!ok) throw runtime_error (message);
}

template <typename Ready>
static void until (AudioEngine& engine, Ready ready) {
    check (!engine.in_process_thread (), "expected control thread");
    const auto deadline = g_get_monotonic_time () + 2000000;
    while (!ready ()) {
        check (g_get_monotonic_time () < deadline, "timed out waiting for Dummy");
        g_usleep (50);
    }
}

static void cycles (AudioEngine& engine) {
    auto count = make_shared<atomic<unsigned>> (0);
    PBD::ScopedConnection watch;
    InternalSend::CycleStart.connect_same_thread (watch, [count] (pframes_t) { ++*count; });
    until (engine, [&] { return count->load () >= 2; });
}

struct Ports {
    shared_ptr<Port> out, in, side;
    explicit Ports (Session& s) {
        auto bus = s.route_by_name ("Probe");
        check (bus && s.master_out (), "missing bus");
        out = bus->output ()->audio (0);
        in = s.master_out ()->input ()->audio (0);
        side = s.master_out ()->input ()->audio (1);
        check (out && in && side, "missing port");
    }

    void state (bool on) const {
        auto exact = [] (const Port& port, const string& peer) {
            unique_ptr<XMLNode> node (&port.get_state ());
            auto entries = node->children ("Connection");
            string value;
            return peer.empty () ? entries.empty () : entries.size () == 1 &&
                entries.front ()->get_property ("other", value) && value == peer;
        };
        check (exact (*out, on ? in->name () : "") && exact (*in, on ? out->name () : "") &&
               exact (*side, ""), "wrong cached endpoints");
    }

    void verify (bool on) const {
        check (out->connected_to (in.get ()) == on && in->connected_to (out.get ()) == on &&
               !side->connected (), "wrong live graph");
        state (on);
    }
};

struct Seen {
    atomic<unsigned> edits {0}, pad {0}, source {0}, sink {0};
    atomic<bool> armed {false}, wrong {false}, done {false};
};

static void rapid (Session& s, bool on, unsigned pairs) {
    auto& engine = s.engine ();
    const Ports p (s);
    p.verify (true);
    const unsigned total = on ? 2 : 3;
    const string name = on ? "ReverseOn" : "ReverseOff";
    cout << "Checking " << name << " on rolling transport" << endl;
    auto seen = make_shared<Seen> ();
    PBD::ScopedConnection events, output, input, graph;
    engine.PortConnectedOrDisconnected.connect_same_thread (events,
        [=] (weak_ptr<Port> a, const string&, weak_ptr<Port> b, const string&, bool con) {
            auto src = a.lock (), dst = b.lock ();
            if (src == p.out && dst == p.side) ++seen->pad;
            if ((src == p.out && dst == p.in) || (src == p.in && dst == p.out)) {
                if (!seen->armed || (src == p.in) != (on && seen->edits == 0) ||
                    con != (seen->edits == 1)) seen->wrong = true;
                ++seen->edits;
            }
        });
    // Ignore synchronous Port::disconnect notifications on the control thread.
    p.out->ConnectedOrDisconnected.connect_same_thread (output, [=] (auto a, auto b, bool con) {
        if (seen->armed && b == p.in) {
            if (a != p.out || con != (seen->source == 1)) seen->wrong = true;
            ++seen->source;
        }
    });
    p.in->ConnectedOrDisconnected.connect_same_thread (input, [=] (auto a, auto b, bool con) {
        if (seen->armed && b == p.out) {
            if (a != p.in || con != (seen->sink == 1)) seen->wrong = true;
            ++seen->sink;
        }
    });
    engine.GraphReordered.connect_same_thread (graph, [=] {
        if (seen->edits == total) seen->done = true;
    });

    cycles (engine);
    {
        PBD::Mutex::Lock lock (engine.process_lock ());
        if (on) {
            check (!p.in->disconnect_all (), "reverse disconnect_all");
        } else {
            check (!p.in->disconnect (p.out.get ()) && !p.in->connect (p.out.get ()), "first two edits");
        }
        // A second pair shares the same source. Only its last event may change its cache.
        for (unsigned i = 0; i < pairs; ++i) {
            check (!p.side->connect (p.out.get ()) && !p.side->disconnect (p.out.get ()), "side pair");
        }
        check (!(on ? p.in->connect (p.out.get ()) : p.in->disconnect (p.out.get ())), "last edit");
        seen->armed = true;
    }
    until (engine, [&] { return seen->pad > 0; });
    auto inside = [&] {
        return seen->edits == total - 1 && seen->source == total - 1 && seen->sink == total - 1;
    };
    check (inside (), "missed reverse window");
    p.verify (on);
    const auto sample = s.transport_sample ();
    check (s.transport_rolling () && !s.save_state (name) && inside () && s.transport_rolling (),
           "save crossed reverse window or transport stopped");
    until (engine, [&] { return seen->done.load (); });
    check (seen->source == total && seen->sink == total && seen->edits == total &&
           !seen->wrong && seen->pad == 2 * pairs, "missing or reordered notification");
    p.verify (on);
    cout << "SAVED " << name << " events=" << total << " per endpoint, rolling at " << sample << endl;
}

static void seed (Session*& s, unsigned pairs) {
    auto& engine = s->engine ();
    check (s->new_audio_route (1, 1, nullptr, 1, "Probe", PresentationInfo::AudioBus,
                               PresentationInfo::max_order).size () == 1, "create bus");
    {
        Ports p (*s);
        p.verify (false);
        cycles (engine);
        // Exercise the three-argument entry used by JACK, with no server or device.
        auto a = engine.make_port_name_non_relative (p.out->name ());
        auto b = engine.make_port_name_non_relative (p.in->name ());
        engine.connect_callback (a, b, true);
        p.state (true);
        engine.connect_callback (a, b, false);
        p.verify (false);
        PBD::Mutex::Lock lock (engine.process_lock ());
        check (!p.in->connect (p.out.get ()), "initial connect");
    }
    cycles (engine);
    s->request_roll ();
    until (engine, [&] { return s->transport_rolling () && s->transport_sample () >= 4096; });
    rapid (*s, true, pairs);
    rapid (*s, false, pairs);
    s->request_stop ();
    until (engine, [&] { return s->transport_stopped (); });

    auto delivered = make_shared<atomic<unsigned>> (0);
    auto pending = make_shared<atomic<bool>> (false);
    PBD::ScopedConnection watch, drop;
    {
        Ports p (*s);
        engine.PortConnectedOrDisconnected.connect_same_thread (watch,
            [delivered, a = weak_ptr<Port> (p.out), b = weak_ptr<Port> (p.in)]
            (weak_ptr<Port> w, const string&, weak_ptr<Port> v, const string&, bool) {
                if (!w.owner_before (a) && !a.owner_before (w) &&
                    !v.owner_before (b) && !b.owner_before (v)) ++*delivered;
            });
        Port::PortSignalDrop.connect_same_thread (drop, [pending, delivered] {
            *pending = delivered->load () == 0;
        });
        cycles (engine);
        {
            PBD::Mutex::Lock lock (engine.process_lock ());
            check (!p.in->connect (p.out.get ()) && !p.in->disconnect (p.out.get ()) &&
                   !p.in->connect (p.out.get ()), "closing edits");
        }
        p.verify (true);
        check (!s->save_state ("Closing") && !delivered->load (), "missed pending close");
    }
    SessionUtils::unload_session (s);
    s = nullptr;
    check (pending->load () && !engine.running (), "no pending batch at PortSignalDrop");
    cout << "CLOSED pending at PortSignalDrop" << endl;
}

int main (int argc, char** argv) {
    if (argc != 2) return 2;
    SessionUtils::init ();
    Config->set_input_auto_connect (ManualConnect);
    Config->set_output_auto_connect (ManualConnect);
    auto engine = AudioEngine::create ();
    const string path = Glib::get_current_dir () + "/ProbeTest";
    Session* s = nullptr;
    int status = 0;
    try {
        check (!!engine->set_backend ("None (Dummy)", "Unit-Test", ""), "Dummy");
        check (!engine->set_sample_rate (48000) && !engine->set_buffer_size (4096) && !engine->start (), "start");
        BusProfile profile;
        profile.master_out_channels = 2;
        s = new Session (*engine, path, "ProbeTest", &profile);
        seed (s, stoul (argv[1]));
        for (string name : {"ReverseOff", "Closing", "ReverseOn"}) {
            check (!engine->set_buffer_size (256) && !engine->start (), "restart");
            s = new Session (*engine, path, name);
            check (s->snap_name () == name, "wrong snapshot");
            cycles (*engine);
            Ports (*s).verify (name != "ReverseOff");
            SessionUtils::unload_session (s);
            s = nullptr;
            cout << "REOPENED " << name << endl;
        }
        cout << "PASS pending close and reverse edits" << endl;
    } catch (const exception& e) {
        cerr << "lifecycle: " << e.what () << endl;
        status = 2;
    }
    if (s) SessionUtils::unload_session (s);
    else if (engine->running ()) engine->stop ();
    SessionUtils::cleanup ();
    return status;
}
