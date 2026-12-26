// SPDX-License-Identifier: GPL-3.0-or-later
// A new process and Dummy instance for each recording batch and the final read.
#include <algorithm>
#include <array>
#include <atomic>
#include <fstream>
#include <functional>
#include <glibmm/miscutils.h>
#include <iostream>
#include <map>
#include <memory>
#include <stdexcept>
#include <string>
#include <tuple>

#include "common.h"
#include "ardour/audio_backend.h"
#include "ardour/audio_port.h"
#include "ardour/audio_track.h"
#include "ardour/audioengine.h"
#include "ardour/audiofilesource.h"
#include "ardour/audioregion.h"
#include "ardour/automation_control.h"
#include "ardour/automation_list.h"
#include "ardour/butler.h"
#ifdef RECORD_GUARD_EDGES
#include "ardour/disk_writer.h"
#endif
#include "ardour/internal_send.h"
#include "ardour/location.h"
#include "ardour/monitor_control.h"
#include "ardour/playlist.h"
#include "ardour/plugin_insert.h"
#include "ardour/plugin_manager.h"
#include "ardour/rc_configuration.h"

using namespace ARDOUR;
using namespace std;

namespace {
const string compressor = "urn:ardour:a-comp#stereo";
const string delay = "urn:dawlab:routing-delay";

void check (bool ok, const string& error)
{
	if (!ok) {
		throw runtime_error (error);
	}
}

template<typename Predicate>
void wait_until (Session& session, const char* message, Predicate ready)
{
	auto const deadline = g_get_monotonic_time () + 5000000;
	while (g_get_monotonic_time () < deadline) {
		{
			PBD::Mutex::Lock lock (session.engine ().process_lock ());
			if (ready ()) {
				return;
			}
		}
		g_usleep (1000);
	}
	PBD::Mutex::Lock lock (session.engine ().process_lock ());
	cerr << "transport=" << session.transport_sample () << " stopped=" << session.transport_stopped ()
	     << " record=" << session.record_status () << " butler=" << session.butler ()->transport_work_requested () << endl;
	throw runtime_error (message);
}

shared_ptr<AutomationControl> control (PluginInsert& pi, unsigned index)
{
	auto c = pi.automation_control (Evoral::Parameter (PluginAutomation, 0, index));
	check (!!c, "Missing ACE control");
	return c;
}

shared_ptr<PluginInsert> insert (Session& session, AudioTrack& track, const string& uri)
{
	const auto& plugins = PluginManager::instance ().lv2_plugin_info ();
	auto it = find_if (plugins.begin (), plugins.end (), [&] (const auto& p) { return p->unique_id == uri; });
	check (it != plugins.end (), "LV2 not found: " + uri);
	auto p = (*it)->load (session);
	check (!!p, "Cannot load " + uri);
	auto pi = make_shared<PluginInsert> (session, track, p);
	check (track.add_processor (pi, PreFader) == 0, "Cannot insert " + uri);
	pi->enable (true);
	return pi;
}

void setup (Session& s)
{
	s.config.set_default_time_domain (Temporal::AudioTime);
	s.set_session_extents (timepos_t (0), timepos_t (120000));
	auto tracks = s.new_audio_track (2, 2, nullptr, 1, "Voice", PresentationInfo::max_order, Normal, false);
	check (tracks.size () == 1, "Cannot create Voice");
	auto track = tracks.front ();
	auto input = track->input ();
	{
		PBD::Mutex::Lock lock (s.engine ().process_lock ());
		check (!input->connect (input->audio (0), "system:capture_5"), "Left Dummy input");
		check (!input->connect (input->audio (1), "system:capture_8"), "Right Dummy input");
	}
	track->set_align_choice (UseExistingMaterial, true);
	auto ace = insert (s, *track, compressor);
	insert (s, *track, delay);
	control (*ace, 3)->set_value (4, PBD::Controllable::NoGroup);
	auto threshold = control (*ace, 4);
	{
		PBD::Mutex::Lock lock (s.engine ().process_lock ());
		for (samplepos_t start : {12013, 42019}) {
			for (auto point : {pair<int, int> {0, -8}, {3500, -8}, {6000, -42}, {14000, -42}}) {
				threshold->alist ()->fast_simple_add (timepos_t (start + point.first), point.second);
			}
		}
	}
	threshold->set_automation_state (Play);
	auto punch = new Location (s, timepos_t (12013), timepos_t (24516), "Punch", Location::IsAutoPunch);
	s.locations ()->add (punch);
	s.config.set_punch_in (true);
	s.config.set_punch_out (true);
}

// Layer order, region ID, timeline position, length and the two physical sources.
using Clips = map<uint64_t, tuple<string, samplepos_t, samplecnt_t, string, string>>;

Clips snapshot (AudioTrack& track)
{
	Clips clips;
	auto regions = track.playlist ()->region_list ();
	for (const auto& r : *regions) {
		check (r->sources ().size () == 2 && r->start ().samples () == 0, "Invalid clip");
		check (clips.emplace (r->layering_index (), make_tuple (r->id ().to_s (), r->first_sample (), r->length_samples (),
		        r->source (0)->id ().to_s (), r->source (1)->id ().to_s ())).second, "Duplicate layer");
	}
	return clips;
}

[[maybe_unused]] void replay_history (Session& s, AudioTrack& track, unsigned count)
{
	auto const full = snapshot (track);
	check (s.restore_history ("Base") == 0 && s.undo_depth () == count && !s.redo_depth (), "Missing capture history");
	Clips expected = full;
	for (unsigned i = count; i > 0; --i) {
		s.undo (1);
		check (expected.erase (i - 1) && snapshot (track) == expected && s.undo_depth () == i - 1, "Reloaded undo mismatch");
	}
	for (auto const& c : full) {
		s.redo (1);
		expected.insert (c);
		check (snapshot (track) == expected && s.redo_depth () == count - expected.size (), "Reloaded redo mismatch");
	}
	cout << "HISTORY " << count << endl;
}

void save (Session& s, const string& label)
{
	check (s.save_state ("Base") == 0, "Cannot save Base");
	ifstream src (s.path () + "/Base.ardour", ios::binary);
	ofstream dst (label + ".xml", ios::binary);
	dst << src.rdbuf ();
	dst.close ();
	check (src && dst, "Snapshot copy failed");
}

string checksum (const void* data, size_t size)
{
	auto sha = g_compute_checksum_for_data (G_CHECKSUM_SHA256, static_cast<const guchar*> (data), size);
	string result (sha);
	g_free (sha);
	return result;
}

string file_checksum (const AudioFileSource& source)
{
	gchar* bytes = nullptr;
	gsize size = 0;
	check (g_file_get_contents (source.path ().c_str (), &bytes, &size, nullptr), "Cannot read captured audio");
	auto sha = checksum (bytes, size);
	g_free (bytes);
	return sha;
}

#ifdef RECORD_GUARD_EDGES
#include "record_guard_edges.h"
#else
const char* const generator = "Sine Wave 1K, 1/3 Oct";

void record (Session& s, AudioTrack& track, PluginInsert& ace, unsigned trial)
{
	const samplepos_t start = trial <= 2 ? 12013 : 42019;
	const samplepos_t end = start + (trial <= 2 ? 12503 : 12709);
	auto punch = s.locations ()->auto_punch_location ();
	check (punch && s.config.get_punch_in () && s.config.get_punch_out (), "Punch disabled");
	if (punch->start_sample () != start) {
		check (!punch->set (timepos_t (start), timepos_t (end)), "Punch change failed");
	}
	cout << "PUNCH " << punch->start_sample () << ' ' << punch->end_sample () << endl;
	check (punch->start_sample () == start && punch->end_sample () == end, "Punch range");
	auto before = snapshot (track);
	auto const depth = s.undo_depth ();
	auto const preroll = start - 8192;
	s.request_locate (preroll, true, MustStop);
	wait_until (s, "Locate timeout", [&] {
		return s.transport_stopped () && s.transport_sample () == preroll && !s.butler ()->transport_work_requested ();
	});
	if (trial % 2) {
		s.set_all_tracks_record_enabled (true);
	} // leave armed for the immediate next take
	wait_until (s, "Arming timeout", [&] {
		return track.rec_enable_control ()->get_value () > 0 && track.write_source (0) && track.write_source (1);
	});
	auto left = track.write_source (0);
	auto right = track.write_source (1);
	check (left && right && left != right && left->length ().samples () == 0 && right->length ().samples () == 0,
	       "Missing or nonempty write sources");

	struct Pass {
		atomic<int> complete {0}, xruns {0};
		atomic<bool> done {false}, stopped {false};
		float low = 0, high = -60, reduction = 0;
		array<array<Sample, 48>, 2> reference;
		bool sampled = false, ramp = false;
	};
	auto result = make_shared<Pass> ();
	PBD::ScopedConnectionList signals;
	s.RecordPassCompleted.connect_same_thread (signals, [result] { ++result->complete; });
	s.maybe_enable_record (false);
	s.Xrun.connect_same_thread (signals, [result] (samplepos_t sample) { if (sample >= 0) ++result->xruns; });
	// Observe at the end of the process cycle. Polling process_lock while
	// rolling can itself cause AudioEngine::process_callback to skip blocks.
	auto const first = start + track.input ()->connected_latency (false);
	array<shared_ptr<AudioPort>, 2> ports {track.input ()->audio (0), track.input ()->audio (1)};
	Session::SendFeedback.connect_same_thread (signals, [&s, result, start, end, first, ports, plug = ace.plugin ()] {
		// In this pre-insert recording the route and writer both include
		// playback latency. Predict the first recorded period from an
		// unsplit pre-punch block, shifted only by capture latency.
		auto const pos = s.transport_sample ();
		auto const block = s.get_block_size ();
		if (!result->sampled && pos >= start - 4096 && pos < start && Port::port_offset () == 0) {
			auto offset = (first - (pos - block)) % 48;
			for (unsigned i = 0; i < ports.size (); ++i) {
				AudioBuffer const& buf = ports[i]->get_audio_buffer (block);
				copy_n (buf.data (offset), 48, result->reference[i].begin ());
			}
			result->sampled = true;
		}
		if (result->complete && s.transport_stopped () && !s.butler ()->transport_work_requested ()) {
			result->stopped = true;
		} else if (s.actively_recording ()) {
			auto t = plug->get_parameter (4);
			result->ramp |= t < -14 && t > -36;
			result->low = min (result->low, t);
			result->high = max (result->high, t);
			result->reduction = max (result->reduction, plug->get_parameter (6));
		} else if (s.transport_sample () >= end + 4096) {
			result->done = true;
		}
	});
	s.request_roll ();
	auto deadline = g_get_monotonic_time () + 5000000;
	while (!result->done && !result->xruns && g_get_monotonic_time () < deadline) {
		g_usleep (1000);
	}
	check (!result->xruns, "Xrun");
	if (!result->done) {
		PBD::Mutex::Lock lock (s.engine ().process_lock ());
		cerr << "transport=" << s.transport_sample () << " stopped=" << s.transport_stopped ()
		     << " record=" << s.record_status () << " pass=" << result->complete << " low=" << result->low << endl;
		throw runtime_error ("Punch-out timeout");
	}
	s.request_stop ();
	deadline = g_get_monotonic_time () + 5000000;
	while (!result->stopped && g_get_monotonic_time () < deadline) {
		g_usleep (1000);
	}
	check (result->stopped && !result->xruns && !s.capture_xruns (), "Stop timeout or xrun");
	signals.drop_connections ();
	auto low = result->low, high = result->high, reduction = result->reduction;
	if (!(trial % 2)) {
		s.set_all_tracks_record_enabled (false);
		wait_until (s, "Disarming timeout", [&] { return track.rec_enable_control ()->get_value () == 0; });
	}
	check (result->sampled, "Missing pre-punch phase reference");
	cout << "PHASE " << trial;
	for (auto const& ref : result->reference) {
		cout << ' ' << checksum (ref.data (), ref.size () * sizeof (Sample));
	}
	cout << endl;
	auto after = snapshot (track);
	const auto frames = left->length ().samples ();
	cout << "TAKE " << trial << ' ' << start << ' ' << end << ' ' << frames << ' ' << right->length ().samples ()
	     << ' ' << low << ' ' << high << ' ' << reduction << ' ' << depth << ' ' << s.undo_depth ()
	     << ' ' << after.size () << ' ' << left->natural_position ().samples () << ' ' << right->natural_position ().samples () << endl;
	check (result->complete == 1 && after.size () == trial && before.size () + 1 == trial, "Record pass count");
	auto expected = before;
	auto const& id = get<0> (after.at (trial - 1));
	expected.emplace (trial - 1, make_tuple (id, start, end - start, left->id ().to_s (), right->id ().to_s ()));
	check (after == expected, "New clip or previous layers changed");
	cout << "CLIP " << trial << ' ' << id << ' ' << left->id () << ' ' << right->id () << endl;
	check (frames == end - start && right->length ().samples () == frames, "Punch length");
	check (left->natural_position ().samples () == start && right->natural_position ().samples () == start, "Source timestamp");
	check (low < -38 && high > -12 && result->ramp && reduction > 1 && ace.enabled (), "ACE automation/compression inactive");
	// Check both complete files again from Python after the following take,
	// undo/redo, session shutdown and every subsequent load.
	cout << "FILE " << trial << ' ' << file_checksum (*left) << ' ' << file_checksum (*right) << endl;
	check (s.undo_depth () == depth + 1 && !s.redo_depth (), "Capture was not one command");
	s.undo (1);
	check (snapshot (track) == before && s.undo_depth () == depth && s.redo_depth () == 1, "Undo lost prior take");
	s.redo (1);
	check (snapshot (track) == after && s.undo_depth () == depth + 1 && s.redo_depth () == 0, "Redo altered take");
	save (s, "take-" + to_string (trial));
}

void warm_up (Session& s)
{
	check (s.wait_for_auto_connect (), "AutoConnect timeout");
	// CycleStart is emitted only after the engine's silent startup cycles.
	auto cycles = make_shared<atomic<unsigned>> (0);
	PBD::ScopedConnection connection;
	InternalSend::CycleStart.connect_same_thread (connection, [cycles] (pframes_t) { ++*cycles; });
	auto deadline = g_get_monotonic_time () + 5000000;
	while (cycles->load () < 5 && g_get_monotonic_time () < deadline) {
		g_usleep (1000);
	}
	check (cycles->load () >= 5, "Dummy did not finish starting");
}

void exercise (Session& s, int stage)
{
	if (!stage) {
		setup (s);
	}
	warm_up (s);
	auto track = dynamic_pointer_cast<AudioTrack> (s.route_by_name ("Voice"));
	check (track && s.naudiotracks () == 1, "Unexpected track");
	auto ace = dynamic_pointer_cast<PluginInsert> (track->nth_plugin (0));
	auto delayed = dynamic_pointer_cast<PluginInsert> (track->nth_plugin (1));
	check (ace && delayed && ace->plugin ()->unique_id () == compressor && delayed->plugin ()->unique_id () == delay,
	       "Missing or reordered plugins");
	auto threshold = control (*ace, 4);
	check (threshold->automation_playback () && threshold->alist ()->size () == 8, "Automation not restored");
	check (ace->enabled () && delayed->enabled (), "Bypassed plugin");
	wait_until (s, "Latency or routing not ready", [&] {
		return track->input ()->audio (0)->connected_to ("system:capture_5") &&
		       track->input ()->audio (1)->connected_to ("system:capture_8") &&
		       track->output ()->audio (0)->connected_to (s.master_out ()->input ()->audio (0).get ()) &&
		       track->output ()->audio (1)->connected_to (s.master_out ()->input ()->audio (1).get ()) &&
		       delayed->signal_latency () == 37 && track->signal_latency () == 37 &&
		       track->input ()->connected_latency (false) == 73 + s.get_block_size () * 3 / 4 + Port::resampler_latency () &&
		       s.worst_output_latency () == 31 + s.get_block_size () / 4 + Port::resampler_latency ();
	});
	cout << "SETUP " << stage << ' ' << s.get_block_size () << ' ' << ace->enabled () << ' ' << delayed->enabled ()
	     << ' ' << threshold->automation_playback () << ' ' << threshold->alist ()->size ()
	     << ' ' << delayed->signal_latency () << ' ' << track->signal_latency ()
	     << ' ' << track->input ()->connected_latency (false) << ' ' << s.worst_output_latency () << endl;
	check (track->alignment_style () == ExistingMaterial, "Unexpected alignment");
	check (snapshot (*track).size () == unsigned (stage * 2), "Wrong count on load");
	if (stage) {
		replay_history (s, *track, stage * 2);
	}
	if (stage == 2) {
		save (s, "reopened");
		return;
	}
	track->monitoring_control ()->set_value (MonitorInput, PBD::Controllable::NoGroup);
	record (s, *track, *ace, stage * 2 + 1);
	record (s, *track, *ace, stage * 2 + 2);
}

#endif
} // namespace

int main (int argc, char** argv)
{
	if (argc != 3 || Glib::get_current_dir () != "/job" || !ifstream (".record-guard-synthetic")) {
		return 2;
	}
	const int block = stoi (argv[1]), stage = stoi (argv[2]);
#ifdef RECORD_GUARD_EDGES
	if ((block != 64 && block != 128 && block != 256 && block != 512 && block != 1024) || stage < 0 || stage > 1) {
#else
	if ((block != 256 && block != 512) || stage < 0 || stage > 2) {
#endif
		return 2;
	}
	SessionUtils::init ();
	Session* session = nullptr;
	int rc = 0;
	try {
		Config->set_save_history (true);
		Config->set_port_resampler_quality (17);
		Config->set_setup_sidechain (false);
		Config->set_monitoring_model (SoftwareMonitoring);
		Config->set_input_auto_connect (ManualConnect);
		auto engine = AudioEngine::create ();
		check (!!engine->set_backend ("None (Dummy)", "Unit-Test", ""), "Dummy missing");
#if defined(RECORD_GUARD_COLD) || defined(RECORD_GUARD_TAIL)
		// Give the synthetic control thread more wall time at B=64.
		// Sample rate, transport speed and latency in frames stay unchanged.
		if (block == 64) {
			check (!engine->current_backend ()->set_driver ("Half Speed"), "Dummy pacing");
		}
#endif
		check (!engine->set_device_name (generator) && !engine->set_sample_rate (48000)
		       && !engine->set_buffer_size (block) && !engine->set_systemic_input_latency (73)
		       && !engine->set_systemic_output_latency (31) && !engine->start (), "Cannot start Dummy");
		BusProfile profile;
		profile.master_out_channels = 2;
		session = new Session (*engine, Glib::build_filename (Glib::get_current_dir (), "Base"), "Base", stage ? nullptr : &profile);
		engine->set_session (session);
		check (session->sample_rate () == 48000 && session->get_block_size () == unsigned (block), "Unexpected rate/block");
		exercise (*session, stage);
		cout << "PASS " << stage << endl;
	} catch (const exception& e) {
		cerr << "Record guard: " << e.what () << endl;
		rc = 1;
	}
	if (session) {
		SessionUtils::unload_session (session);
	}
	SessionUtils::cleanup ();
	return rc;
}
