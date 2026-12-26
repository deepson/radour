// SPDX-License-Identifier: GPL-3.0-or-later
// Observe real Dummy callbacks. No fake notifications, sleeps or I/O on the process thread.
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

struct Edge {
    shared_ptr<Port> from, to;

    bool live () const {
        const bool on = from->connected_to (to.get ());
        vector<string> a, b;
        check (on == to->connected_to (from.get ()) &&
               from->get_connections (a) == int (on) && to->get_connections (b) == int (on),
               "unexpected live graph");
        return on;
    }

    void set (bool on) const {
        check ((on ? from->connect (to.get ()) : from->disconnect_all ()) == 0, "edit");
        check (live () == on, "edit not applied");
    }
};

static Edge edge (Session& s) {
    auto bus = s.route_by_name ("Probe");
    check (bus && s.master_out (), "missing route");
    Edge e {bus->output ()->audio (0), s.master_out ()->input ()->audio (0)};
    check (e.from && e.to, "missing port");
    return e;
}

static bool remembered (const shared_ptr<Port>& p) {
    unique_ptr<XMLNode> state (&p->get_state ());
    return !state->children ("Connection").empty ();
}

// Each operation produces one event for the test edge. Extra events on an
// unrelated engine-only pair widen the interval between consecutive edits.
struct Events {
    atomic<unsigned> edits {0}, pad {0};
    atomic<bool> done {false}, wrong_order {false};
};

template <typename Ready>
static void await_control (AudioEngine& engine, Ready ready) {
    check (!engine.in_process_thread (), "unexpected RT context");
    const auto deadline = g_get_monotonic_time () + 2000000;
    while (!ready ()) {
        check (g_get_monotonic_time () < deadline, "event timeout");
        g_usleep (50);
    }
}

static void cycles (AudioEngine& engine) {
    auto count = make_shared<atomic<unsigned>> (0);
    PBD::ScopedConnection watch;
    InternalSend::CycleStart.connect_same_thread (watch, [count] (pframes_t) { ++*count; });
    await_control (engine, [&] { return count->load () >= 2; });
}

static void trial (Session& s, const Edge& test, const Edge& filler, bool final,
                   bool rapid, unsigned pairs, bool via_auto) {
    auto& engine = s.engine ();
    auto seen = make_shared<Events> ();
    const unsigned total = rapid ? 2 : 1;
    check (!engine.in_process_thread (), "trial requires the control thread");
    const string suffix = final ? "On" : "Off";
    PBD::ScopedConnection events, graph;
    engine.PortConnectedOrDisconnected.connect_same_thread (events,
        [=] (weak_ptr<Port> a, const string&, weak_ptr<Port> b, const string&, bool on) {
            const auto from = a.lock (), to = b.lock ();
            if (from == test.from && to == test.to) {
                if (on != (seen->edits + 1 == total ? final : !final)) seen->wrong_order = true;
                ++seen->edits;
            }
            if (from == filler.from && to == filler.to) ++seen->pad;
        });
    engine.GraphReordered.connect_same_thread (graph, [=] {
        if (seen->edits == total) seen->done = true;
    });

    auto save = [&] (const string& label, unsigned phase) {
        const auto name = label + suffix;
        check (test.live () == final && seen->edits == phase, "missed event window before save");
        const bool a = remembered (test.from), b = remembered (test.to);
        const bool idle = s.wait_for_auto_connect (0);
        check (idle, "unrelated AutoConnect work");
        int rc = via_auto ? s.save_state_after_auto_connect (name) : s.save_state (name);
        const unsigned end = seen->edits;
        cout << "SAVE " << name << " live=" << final << " cached=" << a << b
             << " auto_idle=" << idle << " events=" << phase << "-" << end
             << " pad=" << seen->pad << " rc=" << rc << endl;
        check (!rc && test.live () == final && end == phase, "save failed or crossed event boundary");
    };

    cycles (engine);
    {
        PBD::Mutex::Lock lock (engine.process_lock ());
        if (rapid) {
            test.set (!final);
            for (unsigned i = 0; i < pairs; ++i) {
                filler.set (true);
                filler.set (false);
            }
        }
        test.set (final);
    }
    save (rapid ? "Quick" : "Single", 0);
    if (pairs) {
        // Observing a later, unrelated callback proves all recipients of
        // the first edit have already returned, regardless of slot order.
        await_control (engine, [&] { return seen->pad > 0; });
        save ("Overlap", 1);
    }
    await_control (engine, [&] { return seen->done.load (); });
    check (seen->edits == total && !seen->wrong_order && seen->pad == 2 * pairs, "event order/count");
    if (rapid) save ("Published", 2);
}

static void create (Session& s, unsigned pairs, bool via_auto) {
    auto buses = s.new_audio_route (1, 1, nullptr, 1, "Probe", PresentationInfo::AudioBus,
                                    PresentationInfo::max_order);
    check (buses.size () == 1, "create bus");
    auto test = edge (s);
    check (!test.live (), "implicit patch");
    auto& engine = s.engine ();
    Edge filler;
    {
        PBD::Mutex::Lock lock (engine.process_lock ());
        filler.from = engine.register_output_port (DataType::AUDIO, "Extra/out");
        filler.to = engine.register_input_port (DataType::AUDIO, "Extra/in");
    }
    check (filler.from && filler.to && !filler.live (), "extra ports");
    for (bool on : {true, false}) {
        trial (s, test, filler, on, false, 0, via_auto);
        trial (s, test, filler, on, true, pairs, via_auto);
    }
    PBD::Mutex::Lock lock (engine.process_lock ());
    engine.unregister_port (filler.from);
    engine.unregister_port (filler.to);
}

int main (int argc, char** argv) {
    if (argc != 4) return 2;
    const string snapshot = argv[1];
    const bool seed = snapshot == "Demo";
    SessionUtils::init ();
    Config->set_input_auto_connect (ManualConnect);
    Config->set_output_auto_connect (ManualConnect);
    int status = 0;
    Session* s = nullptr;
    auto engine = AudioEngine::create ();
    try {
        check (!!engine->set_backend ("None (Dummy)", "Unit-Test", ""), "Dummy");
        check (!engine->set_sample_rate (48000) && !engine->set_buffer_size (seed ? 4096 : 256)
               && !engine->start (), "engine");
        BusProfile profile;
        profile.master_out_channels = 2;
        s = new Session (*engine, Glib::get_current_dir () + "/Demo", snapshot, seed ? &profile : nullptr);
        if (seed) create (*s, stoul (argv[2]), string (argv[3]) == "auto");
        else {
            check (s->snap_name () == snapshot, "reload");
            cycles (*engine);
            cout << "OPEN " << snapshot << " live=" << edge (*s).live () << endl;
        }
    } catch (const exception& e) {
        cerr << "probe: " << e.what () << endl;
        status = 2;
    }
    if (s) SessionUtils::unload_session (s);
    else engine->stop ();
    SessionUtils::cleanup ();
    return status;
}
