// SPDX-License-Identifier: GPL-3.0-or-later
#include "common.h"
#include "ardour/audio_port.h"
#include "ardour/audio_track.h"
#include "ardour/audioengine.h"
#include "ardour/delayline.h"
#include "ardour/lua_api.h"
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
#include <fstream>
#include <glibmm/miscutils.h>
#include <iostream>
#include <stdexcept>

using namespace std;
using namespace ARDOUR;
using namespace Temporal;
static const string uri = "urn:dawlab:latency-inverter";
static const string preset = "437f117a-5f30-4a43-992e-564d9858d709";

static void check (bool ok, const char* message) {
    if (!ok) throw runtime_error (message);
}

template <typename List>
static auto only (List items) {
    check (items.size () == 1 && items.front (), "route creation");
    return items.front ();
}

static void patch (shared_ptr<Route> from, shared_ptr<Route> to, unsigned n) {
    auto src = from->output ()->audio (0);
    auto dst = to->input ()->audio (n);
    check (src && dst && src->connect (dst.get ()) == 0 && src->connected_to (dst.get ()), "connect");
}

static void seed (Session& s, int frames, const string& action) {
    s.config.set_use_region_fades (false);
    s.config.set_use_transport_fades (false);
    s.config.set_use_monitor_fades (false);
    auto track = only (s.new_audio_track (1, 1, nullptr, 1, "Voice", PresentationInfo::max_order, Normal, false));
    auto dry = only (s.new_audio_route (1, 1, nullptr, 1, "Dry", PresentationInfo::AudioBus, PresentationInfo::max_order));
    auto wet = only (s.new_audio_route (1, 1, nullptr, 1, "Wet", PresentationInfo::AudioBus, PresentationInfo::max_order));
    auto master = s.master_out ();
    check (!!master, "missing master");
    patch (track, dry, 0);
    patch (track, wet, 0);
    patch (dry, master, 0);
    patch (wet, master, 0);
    patch (wet, master, 1);

    vector<Sample> samples (frames);
    ifstream f ("in.f32", ios::binary);
    check (!!f.read (reinterpret_cast<char*> (samples.data ()), frames * sizeof (Sample)), "input PCM");
    auto src = SourceFactory::createWritable (DataType::AUDIO, s, s.session_directory ().sound_path () + "/Test.wav", 48000);
    auto file = dynamic_pointer_cast<SndFileSource> (src);
    check (file && file->write (samples.data (), frames) == frames, "write voice");
    file->flush ();
    file->mark_immutable ();
    PBD::PropertyList props;
    props.add (Properties::name, string ("Voice"));
    props.add (Properties::start, timepos_t (0));
    props.add (Properties::length, timecnt_t (frames));
    auto region = RegionFactory::create (SourceList {src}, props);
    check (!!region, "region");
    track->playlist ()->add_region (region, timepos_t (0));
    s.set_session_extents (timepos_t (0), timepos_t (frames));

    unique_ptr<PluginInfoList> plugins (LV2PluginInfo::discover ([] (auto, auto, auto, auto) {}));
    check (!!plugins, "LV2 discovery");
    auto info = find_if (plugins->begin (), plugins->end (), [] (auto p) { return p->unique_id == uri; });
    check (info != plugins->end (), "missing LV2 probe");
    auto plugin = (*info)->load (s);
    check (!!plugin, "LV2 load");
    auto insert = make_shared<PluginInsert> (s, *wet, plugin);
    check (wet->add_processor (insert, PreFader) == 0, "wet insert");
    auto save = [&] (const string& name) {
        check (s.save_state (name) == 0, "snapshot");
    };
    insert->enable (true);
    save ("On");
    insert->enable (false);
    save ("Bypass");
    insert->enable (true);
    insert->deactivate ();
    save ("Off");
    insert->activate ();
    check (wet->output ()->disconnect () == 0, "disconnect wet bus");
    save ("Unplugged");
    insert->enable (false);
    save ("UnpluggedBypass");
    insert->enable (true);
    insert->deactivate ();
    save ("UnpluggedOff");
    insert->activate ();
    check (track->output ()->audio (0)->disconnect (wet->input ()->audio (0).get ()) == 0, "disconnect source");
    save ("Isolated");
    if (action == "load") return;

    // Dummy reports the topology changes asynchronously. Let it publish
    // them before serializing a new fixture. Never change the render path.
    auto snapshot = [&] (const string& name) {
        if (action == "extended") check (LuaAPI::wait_for_process_callback (4, 1000), "seed cycles");
        save (name);
    };

    patch (track, wet, 0);
    patch (wet, master, 0);
    patch (wet, master, 1);
    snapshot ("Reconnected");

    // Two fan-outs, two independent compensation lines. Wet feeds both
    // Return -> Master L/R and Tail (second inverter) -> optional Master L.
    check (wet->output ()->disconnect () == 0, "detach wet for chain");
    auto ret = only (s.new_audio_route (1, 1, nullptr, 1, "Return", PresentationInfo::AudioBus, PresentationInfo::max_order));
    auto tail = only (s.new_audio_route (1, 1, nullptr, 1, "Tail", PresentationInfo::AudioBus, PresentationInfo::max_order));
    patch (wet, ret, 0);
    patch (wet, tail, 0);
    patch (ret, master, 0);
    patch (ret, master, 1);
    patch (tail, master, 0);
    auto other = (*info)->load (s);
    check (other && other != plugin, "second LV2 instance");
    auto second = make_shared<PluginInsert> (s, *tail, other);
    check (tail->add_processor (second, PreFader) == 0, "tail insert");
    second->enable (true);
    snapshot ("ChainOn");
    check (tail->output ()->disconnect () == 0, "disconnect tail");
    snapshot ("ChainOpen");
    second->deactivate ();
    snapshot ("ChainOff");
}

// Validate saved connections before performing any explicit reconnect.
static void links (shared_ptr<AudioPort> port, initializer_list<shared_ptr<AudioPort>> peers) {
    vector<string> names;
    check (!!port, "missing port");
    if (port->get_connections (names) < 0 || names.size () != peers.size ()) {
        string msg = port->name () + " expected " + to_string (peers.size ()) + " peers, got";
        for (auto const& name : names) msg += " " + name;
        throw runtime_error (msg);
    }
    for (auto const& peer : peers) {
        check (peer && port->connected_to (peer.get ()), "unexpected connection");
    }
}

static shared_ptr<DelayLine> compensation (shared_ptr<Route> route) {
    shared_ptr<DelayLine> line;
    route->foreach_processor ([&] (auto p) {
        if (auto l = dynamic_pointer_cast<DelayLine> (p.lock ())) line = l;
    });
    check (!!line, "missing compensation line");
    return line;
}

struct Timing {
    samplecnt_t voice, published, dry_delay, master;
    samplecnt_t wet = 0, wet_port = 0, return_delay = -1;
    void print (const char* label) const {
        cout << " " << label << "=" << voice << "/" << published << "/" << dry_delay << "/" << master;
        if (return_delay >= 0) cout << "/" << wet << "/" << wet_port << "/" << return_delay;
    }
};

static void render (Session& s, const string& mode, int frames, const string& scenario, int step, bool reconnect) {
    // Same startup barrier as session_utils/common.cc.
    auto warm = [] { check (LuaAPI::wait_for_process_callback (4, 1000), "warmup"); };
    warm ();
    auto track = s.route_by_name ("Voice");
    auto dry = s.route_by_name ("Dry");
    auto wet = s.route_by_name ("Wet");
    auto master = s.master_out ();
    check (track && dry && wet && master && s.snap_name () == mode, "missing route or snapshot");
    auto pi = dynamic_pointer_cast<PluginInsert> (wet->nth_plugin (0));
    check (pi && pi->get_count () == 1 && pi->plugin ()->unique_id () == uri, "missing insert");
    const bool active = mode != "Off" && mode != "UnpluggedOff";
    const bool enabled = active && mode != "Bypass" && mode != "UnpluggedBypass";
    const bool chain = mode.find ("Chain") == 0;
    const bool attached = mode == "On" || mode == "Bypass" || mode == "Off" ||
                          mode == "Reconnected" || mode == "ChainOn";
    const bool tail_active = chain && mode != "ChainOff";
    check (pi->active () == active && pi->enabled () == enabled, "saved insert state");

    auto voice_out = track->output ()->audio (0);
    auto dry_in = dry->input ()->audio (0);
    auto wet_in = wet->input ()->audio (0);
    auto dry_out = dry->output ()->audio (0);
    auto wet_out = wet->output ()->audio (0);
    auto left = master->input ()->audio (0);
    auto right = master->input ()->audio (1);
    auto main_out = master->output ()->audio (0);
    links (track->input ()->audio (0), {});
    links (dry_out, {left});
    if (mode == "Isolated") {
        links (voice_out, {dry_in});
        links (wet_in, {});
    } else {
        links (voice_out, {dry_in, wet_in});
        links (wet_in, {voice_out});
    }
    links (dry_in, {voice_out});
    shared_ptr<DelayLine> return_line;
    auto ret = s.route_by_name ("Return");
    auto tail = s.route_by_name ("Tail");
    if (chain) {
        check (ret && tail && ret->signal_latency () == 0, "missing chain");
        auto second = dynamic_pointer_cast<PluginInsert> (tail->nth_plugin (0));
        check (second && second->get_count () == 1 && second->plugin () != pi->plugin () &&
               second->plugin ()->unique_id () == uri && second->plugin_latency () == 37 &&
               second->active () == tail_active && second->enabled () == tail_active &&
               tail->signal_latency () == (tail_active ? 37 : 0), "tail state");
        links (wet_out, {ret->input ()->audio (0), tail->input ()->audio (0)});
        links (ret->input ()->audio (0), {wet_out});
        links (tail->input ()->audio (0), {wet_out});
        links (ret->output ()->audio (0), {left, right});
        links (right, {ret->output ()->audio (0)});
        return_line = compensation (ret);
    }
    auto verify_outputs = [&] (bool connected) {
        if (chain) {
            auto tail_out = tail->output ()->audio (0);
            auto ret_out = ret->output ()->audio (0);
            if (connected) {
                links (tail_out, {left});
                links (left, {dry_out, ret_out, tail_out});
            } else {
                links (tail_out, {});
                links (left, {dry_out, ret_out});
            }
        } else if (connected) {
            links (wet_out, {left, right});
            links (left, {dry_out, wet_out});
            links (right, {wet_out});
        } else {
            links (wet_out, {});
            links (left, {dry_out});
            links (right, {});
        }
    };
    verify_outputs (attached);
    for (int c = 0; c < 2; ++c) {
        auto out = master->output ()->audio (c);
        vector<string> names;
        check (out && out->get_connections (names) == 1 && names.size () == 1 &&
               names[0] == "system:playback_" + to_string (c + 1), "Dummy playback port");
    }
    auto line = compensation (dry);
    auto read = [=] () -> Timing {
        Timing t {track->playback_latency (), voice_out->private_latency_range (true).max,
                  line->delay (), main_out->private_latency_range (true).max};
        if (return_line) {
            t.wet = wet->playback_latency ();
            t.wet_port = wet_out->private_latency_range (true).max;
            t.return_delay = return_line->delay ();
        }
        return t;
    };
    const Timing loaded = read ();
    Timing patched {};
    if (reconnect) {
        check (!attached && mode != "Isolated", "unexpected reconnect target");
        patch (chain ? tail : wet, master, 0);
        if (!chain) patch (wet, master, 1);
        warm ();
        verify_outputs (true);
        patched = read ();
    }
    auto update = [&] (bool capture_only) {
        // Controlled perturbation, never part of a normal export. Count completed passes.
        PBD::ScopedConnection watch;
        auto capture = make_shared<atomic<unsigned>> (0);
        auto playback = make_shared<atomic<unsigned>> (0);
        s.LatencyUpdated.connect_same_thread (watch, [=] (bool play) {
            if (play) ++*playback;
            else ++*capture;
        });
        if (capture_only) s.engine ().latency_callback (false);
        else s.engine ().update_latencies ();
        warm ();
        check (capture->load () == 1 && playback->load () == (capture_only ? 0u : 1u), "latency callbacks");
    };
    Timing baseline {}, changed {};
    if (step) {
        // Isolate the artificial step from pending startup publication. The CLI
        // case never requests an extra pass. Keep the unmodified reading too.
        update (false);
        baseline = read ();
        // Modify only the two virtual playback ports of this process' Dummy backend.
        // Dummy adds period/4 to the configured range in get_latency_range().
        {
            PBD::Mutex::Lock lock (s.engine ().process_lock ());
            auto& ports = s.engine ().port_engine ();
            for (int c = 1; c <= 2; ++c) {
                auto p = ports.get_port_by_name ("system:playback_" + to_string (c));
                check (!!p, "Dummy port");
                LatencyRange range;
                range.min = range.max = max (step, 0);
                ports.set_latency_range (p, true, range);
            }
        }
        update (false);
        changed = read ();
        if (changed.master != baseline.master + step) {
            loaded.print ("loaded");
            baseline.print ("baseline");
            changed.print ("changed");
            cout << endl;
            throw runtime_error ("unexpected Dummy latency change");
        }
    }
    if (scenario == "capture" || scenario == "refresh") update (scenario == "capture");
    SimpleExport job;
    job.set_session (&s);
    check (job.set_preset (preset), "float preset");
    job.set_name ("Result");
    job.set_folder (Glib::get_current_dir () + "/out");
    job.set_range (0, frames);

    auto first = make_shared<Timing> (Timing {-1, 0, 0, 0});
    PBD::ScopedConnection connection;
    s.ProcessExport.connect_same_thread (connection, [=] (samplecnt_t n) {
        if (n > 0 && first->voice < 0) *first = read ();
        return 0;
    });
    const bool exported = job.run_export ();
    {
        PBD::Mutex::Lock lock (s.engine ().process_lock ());
        connection.disconnect ();
        check (exported && first->voice >= 0, "offline export");
    }
    cout << "PROBE active=" << pi->active () << " enabled=" << pi->enabled ()
         << " lv2=" << pi->plugin_latency () << " wet=" << wet->signal_latency ();
    loaded.print ("loaded");
    if (reconnect) patched.print ("patched");
    if (step) {
        baseline.print ("baseline");
        changed.print ("changed");
    }
    first->print ("render");
    cout << " predicted_shift=" << first->dry_delay + first->master - first->voice;
    if (chain) cout << " return_shift=" << 37 + first->return_delay + first->master - first->voice;
    cout << endl;
    check (pi->active () == active && pi->enabled () == enabled && pi->plugin_latency () == 37 &&
           pi->signal_latency () == (active ? 37 : 0) && wet->signal_latency () == pi->signal_latency () &&
           dry->signal_latency () == 0, "restored LV2 state or reported latency");
    // The driver verifies both compensation lines and compares the full WAV
    // even if the configured latency is wrong.
}

int main (int argc, char** argv) {
    if (argc != 7) return 2;
    const string mode = argv[1];
    const unsigned block = stoul (argv[2]);
    const int frames = stoi (argv[3]);
    const int step = stoi (argv[5]);
    SessionUtils::init ();
    Config->set_input_auto_connect (ManualConnect);
    Config->set_output_auto_connect (ManualConnect);
    int status = 0;
    Session* s = nullptr;
    auto engine = AudioEngine::create ();
    try {
        check (!!engine->set_backend ("None (Dummy)", "Unit-Test", ""), "Dummy");
        // A falling step starts with a nonzero virtual hardware offset.
        if (mode != "seed" && step < 0) check (!engine->set_systemic_output_latency (-step), "Dummy offset");
        check (!engine->set_sample_rate (48000) && !engine->set_buffer_size (block) && !engine->start (), "engine");
        BusProfile profile;
        profile.master_out_channels = 2;
        const string dir = Glib::get_current_dir () + "/Demo";
        if (mode == "seed") s = new Session (*engine, dir, "Demo", &profile);
        else s = new Session (*engine, dir, mode);
        engine->set_session (s);
        check (s->sample_rate () == 48000 && engine->samples_per_cycle () == block, "timing");
        if (mode == "seed") seed (*s, frames, argv[6]);
        else render (*s, mode, frames, argv[4], step, string (argv[6]) == "reconnect");
        check (engine->samples_per_cycle () == block, "period changed");
    } catch (const exception& e) {
        cerr << "latency test: " << e.what () << endl;
        status = 1;
    }
    if (s) SessionUtils::unload_session (s);
    else engine->stop ();
    SessionUtils::cleanup ();
    return status;
}
