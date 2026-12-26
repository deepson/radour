// SPDX-License-Identifier: GPL-3.0-or-later
#include "common.h"
#include "ardour/audio_buffer.h"
#include "ardour/audio_port.h"
#include "ardour/audio_track.h"
#include "ardour/audioengine.h"
#include "ardour/lv2_plugin.h"
#include "ardour/plugin_insert.h"
#include "ardour/process_thread.h"
#include "ardour/rc_configuration.h"
#include "ardour/panner_shell.h"
#include <algorithm>
#include <fstream>
#include <future>
#include <iostream>

using namespace ARDOUR;
using namespace std;
static const DataType A = DataType::AUDIO;
static const ChanCount width (A, 4);
static constexpr int frames = 8381;

static void check (bool ok, const char* message) {
    if (!ok) throw runtime_error (message);
}

static shared_ptr<PluginInsert> insert (Session& session, Route& bus, const PluginInfoList& plugins, string uri, unsigned keys) {
    auto info = find_if (plugins.begin (), plugins.end (), [&] (auto p) { return p->unique_id == uri; });
    check (info != plugins.end (), "LV2 missing");
    auto plugin = (*info)->load (session);
    check (!!plugin, "LV2 load failed");
    auto pi = make_shared<PluginInsert> (session, session, plugin);
    check (pi->sidechain_input_pins ().n_audio () == (keys ? 1u : 0u), "sidechain metadata");
    // The owning route names the ports and reconfigures its processor buffers.
    check (bus.add_processor (pi, PreFader) == 0, "add processor");
    if (keys) check (bus.add_sidechain (pi), "add_sidechain");
    if (keys == 2) pi->sidechain_input ()->add_port ("", A);
    check (pi->sidechain_input_ports ().n_audio () == keys, "key ports");
    check (bus.customize_plugin_insert (pi, 2, width, ChanCount ()), "customize");
    check (pi->get_count () == 2, "replication");
    return pi;
}

static void configure (shared_ptr<PluginInsert> pi, unsigned keys) {
    check (pi->get_count () == 2, "replication after reconfiguration");
    check (pi->plugin (0) != pi->plugin (1), "shared processor");
    ChanMapping inputs[2], outputs[2];
    for (unsigned i = 0; i < 2; ++i) pi->set_output_map (i, ChanMapping ());
    for (unsigned i = 0; i < 2; ++i) {
        auto& in = inputs[i];
        auto& out = outputs[i];
        in.set (A, 0, i);
        if (keys) {
            in.set (A, 1, 4 + (keys == 2 ? 1 - i : 0));
            auto lv2 = dynamic_pointer_cast<LV2Plugin> (pi->plugin (i));
            check (!!lv2, "LV2 cast");
            // ACE mono control indices: attack (ms), release (ms), knee,
            // ratio, threshold (dB), makeup (dB) and sidechain enable.
            lv2->set_parameter (0, 1, 0);
            lv2->set_parameter (1, 10, 0);
            lv2->set_parameter (2, 0, 0);
            lv2->set_parameter (3, 4, 0);
            lv2->set_parameter (4, -24, 0);
            lv2->set_parameter (5, 0, 0);
            lv2->set_parameter (9, 1, 0);
        }
        out.set (A, 0, keys ? 1 - i : i);
        pi->set_input_map (i, in);
        pi->set_output_map (i, out);
    }
    ChanMapping thru;
    thru.set (A, 2, 2);
    pi->set_thru_map (thru);
    check (pi->thru_map () == thru, "thru");
    for (unsigned i = 0; i < 2; ++i) {
        check (pi->input_map (i) == inputs[i] && pi->output_map (i) == outputs[i], "map mismatch");
    }
    pi->activate ();
}

static float sample (int c, int t) {
    if (t < 0 || t >= 8192) return 0.f;
    t %= 1024;
    if (c >= 4) return c == 4 ? ((t >= 40 && t < 560) || t == 888) : (t >= 620 && t < 820);
    if (t == 3 * c) return (c + 1) * 0.125f;
    if (t < 16 || t >= 900) return 0.f;
    return (((t * (c + 2) + c) % 97) - 48) / 128.f;
}

struct Scratch {
    ProcessThread& thread;
    explicit Scratch (ProcessThread& t) : thread (t) { thread.get_buffers (); }
    ~Scratch () { thread.drop_buffers (); }
};

static void render (Session& s, const PluginInfoList& plugins, const string& path, unsigned active_keys, int period) {
    const unsigned keys = max (1u, active_keys); // Silent but connected key in the control run.
    auto tracks = s.new_audio_track (1, 1, nullptr, 4 + keys, "Stem", PresentationInfo::max_order, Normal, false);
    check (tracks.size () == 4 + keys, "tracks");
    auto buses = s.new_audio_route (4, 4, nullptr, 1, "Mix", PresentationInfo::AudioBus, PresentationInfo::max_order);
    check (buses.size () == 1, "bus");
    auto bus = buses.front ();
    auto ace = insert (s, *bus, plugins, "urn:ardour:a-comp", keys);
    auto delay = insert (s, *bus, plugins, "urn:dawlab:routing-delay", 0);
    vector<shared_ptr<AudioPort>> source;
    for (auto track : tracks) {
        const unsigned c = source.size ();
        auto dest = c < 4 ? bus->input ()->audio (c) : ace->sidechain_input ()->audio (c - 4);
        auto port = track->output ()->audio (0);
        check (port && dest && port->connect (dest.get ()) == 0, "port connection");
        check (port->connected_to (dest.get ()), "missing connection in backend");
        source.push_back (port);
    }
    auto& engine = s.engine ();
    vector<float> pcm (4 * frames);
    const int split[] = {1, 37, 2, 64, 5, 113, 127};
    unsigned block = 0, rendered = 0;
    int t = -16384; // Warm up gain smoothing with silence.
    bool complete = false;
    promise<void> done;
    auto finished = done.get_future ();
    PBD::ScopedConnection connection;

    // A missed process_lock makes AudioEngine::process_callback silence
    // output ports even while a control thread holds the lock.
    // Keep injection, no_roll and readback in the same Dummy Freewheel cycle.
    auto cycle = [&] (pframes_t capacity) {
        if (complete) return;
        try {
            check (engine.in_process_thread () && engine.freewheeling (), "outside Dummy freewheel");
            int n = 64;
            if (t >= 0) {
                const int request = period ? period : split[block++ % 7];
                n = min (frames - t, request);
            }
            check (n <= static_cast<int> (capacity), "block exceeds Dummy cycle");
            check (engine.main_thread () && !ProcessThread::have_thread_buffers (), "unexpected scratch state");
            Scratch scratch (*engine.main_thread ());
            for (unsigned c = 0; c < source.size (); ++c) {
                auto buf = source[c]->get_audio_buffer (n).data ();
                for (int i = 0; i < n; ++i) {
                    buf[i] = c == 4 && !active_keys ? 0.f : sample (c, t + i);
                }
            }
            check (bus->no_roll (n, t, t + n, false) == 0, "route processing");
            if (t >= 0) {
                for (int c = 0; c < 4; ++c) {
                    auto data = bus->output ()->audio (c)->get_audio_buffer (n).data ();
                    copy_n (data, n, pcm.data () + c * frames + t);
                }
            }
            t += n;
            ++rendered;
            if (t != frames) return;
            complete = true;
            done.set_value ();
        } catch (...) {
            complete = true;
            done.set_exception (current_exception ());
        }
    };
    {
        PBD::Mutex::Lock lock (engine.process_lock ());
        check (!!bus->panner_shell (), "missing panner shell");
        bus->panner_shell ()->set_bypassed (true);
        configure (ace, keys);
        configure (delay, 0);
        check (bus->nth_plugin (0) == ace && bus->nth_plugin (1) == delay, "insert order");
        check (ace->signal_latency () == 0 && delay->signal_latency () == 37 &&
               bus->signal_latency () == 37, "unexpected latency");
        check (engine.samples_per_cycle () >= 127, "Dummy buffer too short");

        engine.Freewheel.connect_same_thread (connection, cycle);
        check (engine.freewheel (true) == 0, "start freewheel");
    }
    finished.wait ();
    {
        // Wait for the final callback to return before releasing captured state.
        PBD::Mutex::Lock lock (engine.process_lock ());
        connection.disconnect ();
        check (engine.freewheel (false) == 0, "stop freewheel");
    }
    finished.get ();
    cout << "Dummy freewheel blocks=" << rendered << endl;
    ofstream out (path, ios::binary);
    out.exceptions (ios::failbit | ios::badbit);
    out.write (reinterpret_cast<const char*> (pcm.data ()), pcm.size () * sizeof (float));
    out.close ();
}

int main (int argc, char** argv) {
    if (argc != 4 || !getenv ("HOME")) return 2;
    const string mode = argv[2], period = argv[3];
    if (mode != "0" && mode != "1" && mode != "2") return 2;
    if (period != "0" && period != "64" && period != "127") return 2;
    SessionUtils::init ();
    Config->set_setup_sidechain (false);
    Config->set_input_auto_connect (ManualConnect);
    Config->set_output_auto_connect (ManualConnect);
    // Match --no-connect-ports during session setup (including click I/O).
    // Session::post_engine_init releases the block before our explicit wiring.
    Port::set_connecting_blocked (true);
    int status = 0;
    Session* s = nullptr;
    try {
        unique_ptr<PluginInfoList> plugins (LV2PluginInfo::discover ([] (auto, auto, auto, auto) {}));
        s = SessionUtils::create_session (string (getenv ("HOME")) + "/Demo", "Demo", 48000);
        check (s && s->sample_rate () == 48000, "session");
        check (!Port::connecting_blocked (), "session still blocks port connections");
        render (*s, *plugins, argv[1], stoul (mode), stoi (period));
    } catch (const exception& e) {
        cerr << "routing reference: " << e.what () << endl;
        status = 1;
    }
    if (s) SessionUtils::unload_session (s);
    SessionUtils::cleanup ();
    return status;
}
