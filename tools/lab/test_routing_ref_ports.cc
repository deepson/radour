// SPDX-License-Identifier: GPL-3.0-or-later
#include "common.h"
#include "ardour/audioengine.h"
#include "ardour/audio_port.h"
#include <atomic>
#include <future>
#include <iostream>

using namespace ARDOUR;
using namespace std;

// Hold open the interval between Port's signal subscription and publication
// in PortManager::register_port. This is a real port in the Dummy backend.
struct PendingPort : AudioPort {
    PendingPort (const string& name, PortFlags flags) : AudioPort (name, flags) {}
};

static void check (bool ok, const char* message) {
    if (!ok) throw runtime_error (message);
}

static bool remembers (const Port& port, const string& other) {
    unique_ptr<XMLNode> state (&port.get_state ());
    for (auto child : state->children ()) {
        string peer;
        if (child->get_property ("other", peer) && peer == other) return true;
    }
    return false;
}

// Wait for the real Dummy process thread to finish dispatching this event.
static void change (AudioEngine& engine, const string& source, const string& sink, bool connect) {
    auto seen = make_shared<atomic<bool>> (false);
    auto done = make_shared<promise<void>> ();
    auto ready = done->get_future ();
    PBD::ScopedConnection event, graph;
    engine.PortConnectedOrDisconnected.connect_same_thread (event,
        [=] (auto, string a, auto, string b, bool con) {
            if (a == source && b == sink && con == connect) seen->store (true);
        });
    engine.GraphReordered.connect_same_thread (graph, [=] {
        if (seen->exchange (false)) done->set_value ();
    });
    auto& backend = engine.port_engine ();
    {
        PBD::Mutex::Lock lock (engine.process_lock ());
        int rv = connect ? backend.connect (source, sink) : backend.disconnect (source, sink);
        check (rv == 0, "change Dummy connection");
    }
    ready.get ();
}

static void probe (AudioEngine& engine) {
    vector<string> sources, sinks;
    engine.get_physical_inputs (DataType::AUDIO, sources);
    engine.get_physical_outputs (DataType::AUDIO, sinks);
    check (!sources.empty () && !sinks.empty (), "no Dummy physical ports");
    const string source = "Click/audio_out 1";
    const string sink = "Mix/audio_in 1";
    auto click = engine.register_output_port (DataType::AUDIO, source);
    auto mix = engine.register_input_port (DataType::AUDIO, sink);
    PendingPort pending ("auditioner/audio_out 2", IsOutput);
    check (!engine.get_port_by_name (pending.name ()) && pending.port_handle (), "pending port visibility");
    auto stray = make_shared<atomic<unsigned>> (0);
    PBD::ScopedConnection watch;
    pending.ConnectedOrDisconnected.connect_same_thread (watch, [stray] (auto, auto, bool) { ++*stray; });
    auto full = engine.make_port_name_non_relative (source);
    auto dest = engine.make_port_name_non_relative (sink);

    // In the old code the null external endpoint matched a null self
    // lookup. Reconnect then tried to join two outputs, despite no such
    // edge ever being requested by the caller.
    change (engine, full, sinks.front (), true);
    check (remembers (*click, sinks.front ()), "real endpoint missed connect");
    bool leaked = remembers (pending, source);
    if (leaked) cerr << "auditioner falsely stored Click before reconnect" << endl;
    check (pending.reconnect () == 0, "reconnect");
    check (!leaked, "unpublished port recorded a connection belonging to Click");
    change (engine, full, sinks.front (), false);
    check (!remembers (*click, sinks.front ()), "real endpoint missed disconnect");

    change (engine, sources.front (), dest, true);
    check (remembers (*mix, sources.front ()), "input missed connect");
    check (!remembers (pending, sink), "unpublished port recorded a connection belonging to Mix");
    change (engine, sources.front (), dest, false);
    check (!remembers (*mix, sources.front ()), "input missed disconnect");

    change (engine, full, dest, true);
    check (remembers (*click, sink) && remembers (*mix, source), "missing internal connection");
    change (engine, full, dest, false);
    check (!remembers (*click, sink) && !remembers (*mix, source), "stale internal connection");
    check (!stray->load () && !pending.connected (), "unrelated callback reached pending port");
    cout << "PASS Dummy port publication and connection state" << endl;
}

int main () {
    SessionUtils::init ();
    int status = 0;
    auto engine = AudioEngine::create ();
    try {
        check (!!engine->set_backend ("None (Dummy)", "Unit-Test", ""), "Dummy backend");
        check (engine->set_sample_rate (48000) == 0 && engine->start () == 0, "start");
        probe (*engine);
    } catch (const exception& e) {
        cerr << e.what () << endl;
        status = 1;
    }
    engine->remove_session ();
    engine->stop ();
    SessionUtils::cleanup ();
    return status;
}
