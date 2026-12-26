// SPDX-License-Identifier: GPL-3.0-or-later
// Two synthetic actors, one mono ACE sidechain and its return. No clocks or I/O in RT slots.
#include "common.h"
#include "ardour/audio_port.h"
#include "ardour/audio_track.h"
#include "ardour/audioengine.h"
#include "ardour/automation_control.h"
#include "ardour/internal_send.h"
#include "ardour/lv2_plugin.h"
#include "ardour/playlist.h"
#include "ardour/plugin_insert.h"
#include "ardour/rc_configuration.h"
#include "ardour/region_factory.h"
#include "ardour/session_directory.h"
#include "ardour/simple_export.h"
#include "ardour/sndfilesource.h"
#include "ardour/source_factory.h"
#include <algorithm>
#include <atomic>
#include <glibmm/miscutils.h>
#include <iostream>

using namespace std;
using namespace ARDOUR;
using namespace Temporal;
using P = shared_ptr<AudioPort>;
static const string uri = "urn:ardour:a-comp";

static void check (bool ok, const char* message) {
    if (!ok) throw runtime_error (message);
}

template<class Ready>
static void until (AudioEngine& e, Ready ready) {
    check (!e.in_process_thread (), "expected control thread");
    auto end = g_get_monotonic_time () + 3000000;
    while (!ready ()) {
        check (g_get_monotonic_time () < end, "callback timeout");
        g_usleep (30);
    }
}

static void cycles (AudioEngine& e, unsigned count = 2) {
    auto n = make_shared<atomic<unsigned>> (0);
    PBD::ScopedConnection watch;
    InternalSend::CycleStart.connect_same_thread (watch, [n] (pframes_t) { ++*n; });
    until (e, [&] { return *n >= count; });
}

static void voice (Session& s, const string& name, int frames, bool lead) {
    auto tracks = s.new_audio_track (1, 1, nullptr, 1, name, PresentationInfo::max_order, Normal, false);
    check (tracks.size () == 1, "track");
    vector<Sample> pcm (frames);
    for (int i = 2048; i < frames - 2048; ++i) {
        if (lead && (i < 24000 || i >= 72000)) continue;
        pcm[i] = lead ? (i % 104 < 52 ? .5f : -.5f) : (i % 62 < 31 ? .125f : -.125f);
    }
    auto src = SourceFactory::createWritable (DataType::AUDIO, s, s.session_directory ().sound_path () + "/" + name + ".wav", 48000);
    auto file = dynamic_pointer_cast<SndFileSource> (src);
    check (file && file->write (pcm.data (), frames) == frames, "write PCM");
    file->flush ();
    file->mark_immutable ();
    PBD::PropertyList props;
    props.add (Properties::name, name);
    props.add (Properties::start, timepos_t (0));
    props.add (Properties::length, timecnt_t (frames));
    auto region = RegionFactory::create (SourceList {src}, props);
    check (!!region, "region");
    tracks.front ()->playlist ()->add_region (region, timepos_t (0));
}

static void connect_pair (const P& out, const P& in, bool on) {
    check (!(on ? out->connect (in.get ()) : in->disconnect_all ()), "edit");
}

struct GraphPorts {
    P lead, guest, input, ret, key, left, right;
    explicit GraphPorts (Session& s) {
        auto a = s.route_by_name ("Lead"), b = s.route_by_name ("Guest"), bus = s.route_by_name ("Return");
        check (a && b && bus && s.master_out (), "missing route");
        auto pi = dynamic_pointer_cast<PluginInsert> (bus->nth_plugin (0));
        check (pi && pi->active () && pi->enabled () && pi->get_count () == 1 &&
               pi->plugin ()->unique_id () == uri && pi->sidechain_input_ports ().n_audio () == 1 &&
               pi->plugin ()->get_parameter (9) == 1 && pi->plugin ()->get_parameter (4) == -24,
               "ACE or saved sidechain settings");
        lead = a->output ()->audio (0);
        guest = b->output ()->audio (0);
        input = bus->input ()->audio (0);
        ret = bus->output ()->audio (0);
        key = pi->sidechain_input ()->audio (0);
        left = s.master_out ()->input ()->audio (0);
        right = s.master_out ()->input ()->audio (1);
        check (lead && guest && input && ret && key && left && right, "missing port");
    }
    void set (bool on) const {
        connect_pair (lead, key, on);
        connect_pair (ret, right, on);
    }
    string state () const {
        auto edge = [] (const P& a, const P& b) {
            bool on = a->connected_to (b.get ());
            check (on == b->connected_to (a.get ()), "asymmetric live graph");
            return on;
        };
        bool k = edge (lead, key), r = edge (ret, right);
        check (edge (lead, left) && edge (guest, input), "fixed path");
        for (auto p : {lead, guest, input, ret, key, left, right}) {
            vector<string> names;
            int n = (p == lead ? 1 + k : p == key ? k : p == ret || p == right ? r : 1);
            check (p->get_connections (names) == n && int (names.size ()) == n, "unexpected peers");
        }
        return string (k ? "1" : "0") + (r ? "1" : "0");
    }
};

struct Seen {
    atomic<unsigned> keys {0}, returns {0}, pad {0};
    atomic<bool> bad {false}, graph {false}, cycle {false};
};

// Bracket the real delivery from the control thread. A separate pair outside
// the session widens the snapshot window only in the race cases.
static void burst (Session& s, const GraphPorts& p, bool on, unsigned rounds, const string& snap, const string& label = "plain") {
    auto& e = s.engine ();
    auto seen = make_shared<Seen> ();
    const unsigned pairs = snap.empty () ? 0 : 512;
    const unsigned total = 2 * rounds + (pairs ? 2 : 0);
    const string wanted = on ? "11" : "00";
    check (p.state () == wanted && s.transport_rolling (), "burst initial");
    shared_ptr<Port> extra, sink;
    if (pairs) {
        PBD::Mutex::Lock lock (e.process_lock ());
        extra = e.register_output_port (DataType::AUDIO, "Extra/out");
        sink = e.register_input_port (DataType::AUDIO, "Extra/in");
        check (extra && sink, "pad ports");
    }
    PBD::ScopedConnection events, order, next;
    e.PortConnectedOrDisconnected.connect_same_thread (events, [=] (auto w, const string&, auto v, const string&, bool con) {
        auto a = w.lock (), b = v.lock ();
        auto observe = [&] (atomic<unsigned>& count) {
            if (con != (count % 2 ? on : !on)) seen->bad = true;
            ++count;
        };
        if ((a == p.lead && b == p.key) || (b == p.lead && a == p.key)) observe (seen->keys);
        if ((a == p.ret && b == p.right) || (b == p.ret && a == p.right)) observe (seen->returns);
        if (extra && a == extra && b == sink) ++seen->pad;
    });
    e.GraphReordered.connect_same_thread (order, [=] {
        if (seen->keys == total && seen->returns == total) seen->graph = true;
    });
    InternalSend::CycleStart.connect_same_thread (next, [=] (pframes_t) {
        if (seen->graph) seen->cycle = true;
    });
    cycles (e);
    auto slots = e.PortConnectedOrDisconnected.size ();
    const auto t0 = g_get_monotonic_time ();
    {
        PBD::Mutex::Lock lock (e.process_lock ());
        for (unsigned i = 0; i < rounds; ++i) { p.set (!on); p.set (on); }
        if (pairs) {
            p.set (!on);
            for (unsigned i = 0; i < pairs; ++i)
                check (!extra->connect (sink.get ()) && !extra->disconnect (sink.get ()), "pad");
            p.set (on);
        }
    }
    const auto t1 = g_get_monotonic_time ();
    check (seen->keys == 0 && p.state () == wanted, "missed enqueue window");
    until (e, [&] { return seen->keys > 0; });
    const auto first = g_get_monotonic_time ();
    const unsigned at_first = seen->keys.load ();
    long saved = 0;
    if (pairs) {
        until (e, [&] { return seen->pad > 0; });
        auto inside = [&] { return seen->keys == total - 1 && seen->returns == total - 1; };
        check (inside () && p.state () == wanted && s.transport_rolling (), "missed save window");
        const auto start = g_get_monotonic_time ();
        check (!s.save_state (snap), "save");
        saved = g_get_monotonic_time () - start;
        check (inside () && s.transport_rolling (), "save crossed boundary");
    }
    until (e, [&] { return seen->graph.load (); });
    const auto graph = g_get_monotonic_time ();
    until (e, [&] { return seen->cycle.load (); });
    const auto resumed = g_get_monotonic_time ();
    check (seen->keys == total && seen->returns == total && !seen->bad && seen->pad == 2 * pairs &&
           p.state () == wanted && s.transport_rolling (), "event order/count or live graph");
    cout << "BURST " << (pairs ? snap : label) << " slots=" << slots << " edits=" << total * 2 << " pad=" << pairs * 2
         << " live=" << wanted << " first_keys=" << at_first << " edit_us=" << t1-t0 << " wait_us=" << first-t1
         << " dispatch_us=" << graph-first << " save_us=" << saved << " resume_us=" << resumed-graph << endl;
    if (pairs) {
        PBD::Mutex::Lock lock (e.process_lock ());
        e.unregister_port (extra);
        e.unregister_port (sink);
    }
}

static void roll (Session& s) {
    s.request_roll ();
    until (s.engine (), [&] { return s.transport_rolling () && s.transport_sample () > 0; });
}

static void prepare (Session& s, int frames) {
    s.config.set_use_region_fades (false);
    s.config.set_use_transport_fades (false);
    s.config.set_use_monitor_fades (false);
    voice (s, "Lead", frames, true);
    voice (s, "Guest", frames, false);
    s.set_session_extents (timepos_t (0), timepos_t (frames + 480000));
    auto buses = s.new_audio_route (1, 1, nullptr, 1, "Return", PresentationInfo::AudioBus, PresentationInfo::max_order);
    check (buses.size () == 1, "bus");
    auto bus = buses.front ();
    unique_ptr<PluginInfoList> plugins (LV2PluginInfo::discover ([] (auto, auto, auto, auto) {}));
    check (!!plugins, "LV2 discovery");
    auto info = find_if (plugins->begin (), plugins->end (), [] (auto p) { return p->unique_id == uri; });
    check (info != plugins->end (), "missing ACE");
    auto plugin = (*info)->load (s);
    check (!!plugin, "load ACE");
    auto pi = make_shared<PluginInsert> (s, *bus, plugin);
    check (!bus->add_processor (pi, PreFader) && bus->add_sidechain (pi), "add ACE");
    for (auto setting : {pair<int,int> {4, -24}, {9, 1}, {0, 1}, {1, 10}}) {
        auto control = pi->automation_control (Evoral::Parameter (PluginAutomation, 0, setting.first));
        check (!!control, "ACE parameter");
        control->set_value (setting.second, PBD::Controllable::NoGroup);
    }
    pi->enable (true);
    cycles (s.engine ());
    GraphPorts p (s);
    cout << "KEY " << p.key->name () << endl;
    {
        PBD::Mutex::Lock lock (s.engine ().process_lock ());
        connect_pair (p.lead, p.left, true);
        connect_pair (p.guest, p.input, true);
        connect_pair (p.ret, p.right, true);
    }
    cycles (s.engine ());
    check (p.state () == "01" && !s.save_state ("NoKey"), "NoKey");
    {
        PBD::Mutex::Lock lock (s.engine ().process_lock ());
        connect_pair (p.lead, p.key, true);
    }
    cycles (s.engine ());
    check (p.state () == "11" && !s.save_state ("On"), "On");
}

static void seed (Session& s, int frames) {
    prepare (s, frames);
    GraphPorts p (s);
    roll (s);
    for (unsigned n : {8, 32, 96}) burst (s, p, true, n, "");
    burst (s, p, true, 32, "RapidOn");
    {
        PBD::Mutex::Lock lock (s.engine ().process_lock ());
        p.set (false);
    }
    cycles (s.engine ());
    check (p.state () == "00" && !s.save_state ("Off"), "Off");
    burst (s, p, false, 32, "RapidOff");
}

// Hold backend port count and actual route edits constant. Only real AudioPorts
// subscribe to PortConnectedOrDisconnected. No edits to these idle endpoints.
static void measure (Session& s, const GraphPorts& p) {
    auto& e = s.engine ();
    roll (s);
    constexpr unsigned count = 64;
    const auto initial = e.PortConnectedOrDisconnected.size ();
    for (string label : {"base", "raw", "listeners", "subscribed", "after"}) {
        PBD::ScopedConnectionList dummy_slots;
        vector<PortEngine::PortPtr> raw;
        vector<shared_ptr<Port>> ports;
        {
            PBD::Mutex::Lock lock (e.process_lock ());
            for (unsigned i = 0; i < count; ++i) {
                const auto name = label + "/idle " + to_string (i);
                if (label == "raw" || label == "listeners") {
                    raw.push_back (e.port_engine ().register_port (name, DataType::AUDIO, IsInput));
                    check (!!raw.back (), "raw registration");
                } else if (label == "subscribed") {
                    ports.push_back (e.register_input_port (DataType::AUDIO, name));
                    check (!!ports.back (), "registration");
                }
            }
        }
        const unsigned extra = label == "listeners" ? count : 0;
        for (unsigned i = 0; i < extra; ++i)
            e.PortConnectedOrDisconnected.connect_same_thread (dummy_slots, [] (auto, const string&, auto, const string&, bool) {});
        cycles (e, 4);
        check (e.PortConnectedOrDisconnected.size () == initial + ports.size () + extra, "unexpected subscriber count");
        for (int pass = 0; pass < 3; ++pass) burst (s, p, true, 32, "", label);
        {
            PBD::Mutex::Lock lock (e.process_lock ());
            for (auto& port : raw) e.port_engine ().unregister_port (port);
            for (auto& port : ports) e.unregister_port (port);
        }
        ports.clear ();
        cycles (e, 4);
        PBD::Mutex::Lock lock (e.process_lock ());
        e.clear_pending_port_deletions ();
    }
}

static void load (Session& s, const string& name, int frames, const string& action) {
    cycles (s.engine (), 4);
    check (s.snap_name () == name, "snapshot");
    GraphPorts p (s);
    cout << "LIVE " << name << " " << p.state () << endl;
    if (action == "measure") {
        measure (s, p);
        return;
    }
    if (action == "restore") {
        {
            PBD::Mutex::Lock lock (s.engine ().process_lock ());
            p.set (true);
        }
        cycles (s.engine ());
        roll (s);
        burst (s, p, true, 32, "Recalled");
        return;
    }
    SimpleExport job;
    job.set_session (&s);
    check (job.set_preset ("437f117a-5f30-4a43-992e-564d9858d709"), "preset");
    job.set_name ("Result");
    job.set_folder (Glib::get_current_dir () + "/out");
    job.set_range (0, frames);
    check (job.run_export (), "export");
}

#include "stress.h"

int main (int argc, char** argv) {
    if (argc != 5) return 2;
    const string name = argv[1];
    const int frames = stoi (argv[2]);
    const unsigned block = stoul (argv[3]);
    SessionUtils::init ();
    Config->set_input_auto_connect (ManualConnect);
    Config->set_output_auto_connect (ManualConnect);
    Config->set_setup_sidechain (false);
    auto e = AudioEngine::create ();
    Session* s = nullptr;
    int status = 0;
    try {
        check (!!e->set_backend ("None (Dummy)", "Unit-Test", ""), "Dummy");
        check (!e->set_sample_rate (48000) && !e->set_buffer_size (block) && !e->start (), "engine");
        BusProfile profile;
        profile.master_out_channels = 2;
        const string dir = Glib::get_current_dir () + "/Demo";
        s = new Session (*e, dir, name, name == "Demo" ? &profile : nullptr);
        e->set_session (s);
        check (e->samples_per_cycle () == block && s->sample_rate () == 48000, "timing");
        const string action = argv[4];
        if (action == "stress" || action == "negative") stress (s, dir, frames, action == "negative");
        else if (name == "Demo") seed (*s, frames);
        else load (*s, name, frames, argv[4]);
        check (e->samples_per_cycle () == block, "period changed");
        if (s->transport_rolling ()) {
            s->request_stop ();
            until (*e, [&] { return s->transport_stopped (); });
        }
    } catch (const exception& ex) {
        cerr << "voice probe: " << ex.what () << endl;
        status = 2;
    }
    if (s) SessionUtils::unload_session (s);
    else e->stop ();
    SessionUtils::cleanup ();
    return status;
}
