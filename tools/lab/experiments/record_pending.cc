// SPDX-License-Identifier: GPL-3.0-or-later
// Private observer for record_pending.py. Only run inside its Dummy sandbox.
#include <atomic>
#include <fstream>
#include <glib/gstdio.h>
#include <glibmm/miscutils.h>
#include <iostream>
#include <memory>
#include <stdexcept>
#include <string>

#include "common.h"
#include "ardour/audio_port.h"
#include "ardour/audio_track.h"
#include "ardour/audioengine.h"
#include "ardour/audiofilesource.h"
#include "ardour/automation_control.h"
#include "ardour/butler.h"
#include "ardour/playlist.h"
#include "ardour/rc_configuration.h"
#include "ardour/region.h"
#include "ardour/transport_fsm.h"

using namespace ARDOUR;
using namespace std;

namespace {
constexpr samplepos_t first = 12013;
constexpr samplepos_t second = 48017;
constexpr samplecnt_t lead = 4093;
constexpr auto pending = "Base/Base.pending";
constexpr auto old_pending = "Base/previous.pending";
constexpr auto temporary = "Base/Base.tmp";
constexpr auto journal = "Base/Base.reclog";

void check (bool ok, const string& error)
{
	if (!ok) {
		throw runtime_error (error);
	}
}

string read_bytes (const string& path)
{
	ifstream in (path, ios::binary);
	string data (istreambuf_iterator<char> (in), {});
	check (in && !data.empty (), "Missing or empty " + path);
	return data;
}

template<typename Predicate>
void await (const string& message, Predicate ready)
{
	auto const deadline = g_get_monotonic_time () + 8000000;
	while (!ready ()) {
		check (g_get_monotonic_time () < deadline, message);
		g_usleep (1000);
	}
}

bool stopped (Session& s)
{
	return s.transport_stopped () && !s.locate_pending () && !s.global_locate_pending ()
	       && !s.butler ()->transport_work_requested ();
}

void settle (Session& s)
{
	auto const after = s.engine ().processed_samples () + 8 * s.get_block_size ();
	await ("No Dummy callbacks", [&] { return s.engine ().processed_samples () >= after; });
}

#ifdef RECORD_PENDING_LEGACY
constexpr bool legacy = true;

bool prepare (Session& s, const string& mode)
{
	check (mode == "plain", "Legacy control must not start transport");
	s.maybe_enable_record (false);
	return s.get_record_enabled ();
}
#else
constexpr bool legacy = false;

bool prepare (Session& s, const string& mode)
{
	if (mode == "count") {
		return s.try_count_in_record_with_pending ();
	}
	if (mode == "preroll") {
		return s.try_preroll_record_trim_with_pending (second, lead);
	}
	return s.try_enable_record_with_pending ();
}
#endif

// Compare the previous bytes *before* removing the fault. The next valid
// pending save is supposed to replace that XML and retire the old record log.
void refuse (Session& s, AudioTrack& track, const string& mode, const string& fault)
{
	check (s.save_state ("", true) == 0, "Cannot seed pending");
	ofstream (pending, ios::app) << "\n<!-- previous -->\n";
	ofstream (journal) << "previous record log\n";
	const string previous = read_bytes (pending);
	const string snapshot = read_bytes ("Base/Base.ardour");
	const string history = read_bytes ("Base/Base.history");
	auto const original = track.playlist ()->region_list ()->front ();
	auto const left = dynamic_pointer_cast<AudioFileSource> (original->source (0));
	auto const right = dynamic_pointer_cast<AudioFileSource> (original->source (1));
	check (left && right, "Missing existing audio");
	auto const ldata = read_bytes (left->path ());
	auto const rdata = read_bytes (right->path ());
	check (previous.find ("<!-- previous -->") != string::npos, "Previous marker missing");
	bool const publish_fault = fault == "rename";
	bool const suspended = fault == "suspended";
	string const occupied = publish_fault ? pending : temporary;
	string const marker = occupied + "/occupied";
	if (publish_fault) {
		check (!g_rename (pending, old_pending), "Cannot park previous pending");
	}
	if (!suspended) {
		check (!g_mkdir (occupied.c_str (), 0700), "Cannot occupy destination");
		ofstream (marker) << "unrelated";
	}

	struct Events {
		atomic<unsigned> saves {0}, changes {0}, enabled {0}, passes {0}, requests {0};
	};
	auto events = make_shared<Events> ();
	PBD::ScopedConnectionList signals;
	s.SessionSaveUnderway.connect_same_thread (signals, [&s, events] {
		++events->saves;
		if (s.get_record_enabled ()) {
			++events->enabled;
		}
	});
	s.RecordStateChanged.connect_same_thread (signals, [events] { ++events->changes; });
	s.RecordPassCompleted.connect_same_thread (signals, [events] { ++events->passes; });
	s.SaveSessionRequested.connect_same_thread (signals, [events] (string) { ++events->requests; });
	auto const depth = s.undo_depth ();
	auto const back = s.requested_return_sample ();
	auto const errors = s.capture_write_errors ();
	bool accepted;
	if (suspended) {
		Session::StateProtector protector (&s);
		accepted = prepare (s, mode);
	} else {
		accepted = prepare (s, mode);
	}
	// Include callbacks after the call and after the protector's destructor.
	settle (s);
	signals.drop_connections ();
	cout << "FAULT " << mode << ' ' << fault << " accepted=" << accepted << " status=" << s.record_status ()
	     << " saves=" << events->saves << " enabled-at-save=" << events->enabled
	     << " changes=" << events->changes << " passes=" << events->passes << endl;
	check (accepted == legacy && s.record_status () == (legacy ? Enabled : Disabled), "Unexpected arm result");
	check (events->saves == (suspended ? 0u : 1u) && events->enabled == unsigned (legacy)
	       && events->changes == unsigned (legacy) && !events->passes && !events->requests, "Unexpected recording signals");
	{
		// The standalone probe also checks one-shot state with no public getter.
		PBD::Mutex::Lock lock (s.engine ().process_lock ());
		check (stopped (s) && s.transport_sample () == second && s.requested_return_sample () == back,
		       "Transport moved after failure");
		check (!s._count_in_once && !s._count_in_samples && !s.preroll_record_trim_len ()
		       && !s.config.get_punch_in () && !s.config.get_punch_out ()
		       && (legacy || !s._transport_fsm->_punch_rearm.load ()), "Stale count-in, preroll, punch or rearm");
		check (s.have_rec_enabled_track () && track.rec_enable_control ()->get_value () > 0
		       && track.playlist ()->n_regions () == 1 && s.undo_depth () == depth
		       && s.capture_write_errors () == errors, "Failure changed track or playlist");
	}
	check (read_bytes ("Base/Base.ardour") == snapshot && read_bytes ("Base/Base.history") == history
	       && read_bytes (publish_fault ? old_pending : pending) == previous && read_bytes (journal) == "previous record log\n",
	       "Previous snapshot, history or recovery data changed");
	check (read_bytes (left->path ()) == ldata && read_bytes (right->path ()) == rdata,
	       "Failure changed the previous recording");
	if (publish_fault || suspended) {
		check (!g_file_test (temporary, G_FILE_TEST_EXISTS), "Unexpected temporary file");
	}
	if (!suspended) {
		check (read_bytes (marker) == "unrelated" && !g_unlink (marker.c_str ()) && !g_rmdir (occupied.c_str ()),
		       "Occupied directory damaged");
	}
	if (publish_fault) {
		check (!g_rename (old_pending, pending), "Cannot restore previous pending");
	}
	if (legacy) {
		// Never roll with the unprotected result. Only the regression
		// control needs this intervention before retrying.
		s.disable_record (false, true);
	}
}

void exercise (Session& s, const string& mode, const string& stage)
{
	bool const seed = stage == "seed";
	if (seed) {
		s.config.set_default_time_domain (Temporal::AudioTime);
		s.set_session_extents (timepos_t (0), timepos_t (120000));
		auto tracks = s.new_audio_track (2, 2, nullptr, 1, "Voice", PresentationInfo::max_order, Normal, false);
		check (tracks.size () == 1, "Cannot create track");
		auto in = tracks.front ()->input ();
		PBD::Mutex::Lock lock (s.engine ().process_lock ());
		check (!in->connect (in->audio (0), "system:capture_5") && !in->connect (in->audio (1), "system:capture_8"),
		       "Cannot connect Dummy tones");
	}
	check (s.wait_for_auto_connect (), "AutoConnect timeout");
	settle (s);
	auto track = dynamic_pointer_cast<AudioTrack> (s.route_by_name ("Voice"));
	check (track && s.naudiotracks () == 1, "No unique Voice track");
	auto playlist = track->playlist ();
	if (stage == "reopen") {
		auto const clips = playlist->region_list ();
		check (clips->size () == 2 && clips->front ()->first_sample () == first && clips->back ()->first_sample () == second
		       && clips->back ()->start ().samples () == (mode == "preroll" ? lead : 0), "Lost or shifted take on reload");
		return;
	}
	check (playlist->n_regions () == unsigned (!seed), "Wrong initial playlist");
	auto const start = seed ? first : second;
	s.request_locate (start, true, MustStop);
	await ("Locate timeout", [&] {
		PBD::Mutex::Lock lock (s.engine ().process_lock ());
		return stopped (s) && s.transport_sample () == start;
	});
	track->set_align_choice (UseExistingMaterial, true);
	s.set_control (track->rec_enable_control (), 1, PBD::Controllable::NoGroup);
	await ("Arm timeout", [&] {
		PBD::Mutex::Lock lock (s.engine ().process_lock ());
		return track->rec_enable_control ()->get_value () > 0 && s.have_rec_enabled_track ();
	});
	settle (s);
	auto left = track->write_source (0);
	auto right = track->write_source (1);
	auto untouched = [&] {
		return left && right && left != right && track->write_source (0) == left && track->write_source (1) == right
		       && left->length ().samples () == 0 && right->length ().samples () == 0 && s.record_status () == Disabled;
	};
	check (untouched (), "Unexpected initial capture state");
	if (!seed) {
		refuse (s, *track, mode, stage);
		check (untouched (), "Failure wrote or replaced an armed source");
	}

	struct Events {
		atomic<unsigned> passes {0}, saves {0};
		atomic<bool> count {false}, rolling {false}, premature {false};
	};
	auto events = make_shared<Events> ();
	PBD::ScopedConnectionList signals;
	s.RecordPassCompleted.connect_same_thread (signals, [events] { ++events->passes; });
	s.SessionSaveUnderway.connect_same_thread (signals, [&s, events] {
		++events->saves;
		if (s.get_record_enabled ()) {
			events->premature = true;
		}
	});
	Session::SendFeedback.connect_same_thread (signals, [&s, start, events] {
		if (s._count_in_samples) {
			events->count = true;
		}
		if (s.actively_recording () && s.transport_sample () >= start + 8192) {
			events->rolling = true;
		}
	});
	check (prepare (s, mode) && s.get_record_enabled () && events->saves == 1, "Valid attempt refused or save count wrong");
	check (events->premature == legacy, "Wrong arm order on success");
	auto const xml = read_bytes (pending);
	check (xml.find ("<!-- previous -->") == string::npos && !g_file_test (journal, G_FILE_TEST_EXISTS),
	       "Retry did not publish new pending state");
	ofstream ("armed.xml", ios::binary) << xml;
	if (mode == "plain") {
		settle (s);
		check (stopped (s), "Plain activation started transport");
		s.request_roll ();
	}
	await ("Recording timeout", [&] { return events->rolling.load (); });
	s.request_stop ();
	await ("Stop timeout", [&] {
		PBD::Mutex::Lock lock (s.engine ().process_lock ());
		return events->passes && stopped (s);
	});
	signals.drop_connections ();
	s.set_all_tracks_record_enabled (false);
	await ("Disarm timeout", [&] { return !s.have_rec_enabled_track (); });
	check (events->passes == 1 && events->count == (mode == "count") && !s.capture_xruns () && !s.capture_write_errors (),
	       "Wrong number of takes, count-in or capture error");
	auto const offset = mode == "preroll" ? lead : 0;
	auto const frames = left->length ().samples ();
	check (frames > offset && right->length ().samples () == frames && left->natural_position ().samples () == start - offset
	       && right->natural_position ().samples () == start - offset, "Bad stereo source bounds");
	auto const clips = playlist->region_list ();
	check (clips->size () == (seed ? 1u : 2u), "Wrong region count");
	auto const clip = clips->back ();
	check (clip->first_sample () == start && clip->start ().samples () == offset && clip->length_samples () == frames - offset
	       && clip->source (0) == left && clip->source (1) == right, "Unexpected clip or source pair");
	cout << "CAPTURE " << start << ' ' << offset << ' ' << frames << ' ' << clip->id ()
	     << ' ' << left->id () << ' ' << right->id () << endl;
	check (s.save_state (seed ? "Base" : "Retry") == 0, "Cannot save take");
}
} // namespace

int main (int argc, char** argv)
{
	if (argc != 3 || Glib::get_current_dir () != "/job" || !ifstream (".record-pending-synthetic")) {
		return 2;
	}
	string const mode = argv[1], stage = argv[2];
	if ((mode != "plain" && mode != "count" && mode != "preroll")
	    || (stage != "seed" && stage != "open" && stage != "rename" && stage != "suspended" && stage != "reopen")) {
		return 2;
	}
	SessionUtils::init ();
	Session* s = nullptr;
	int rc = 0;
	try {
		Config->set_setup_sidechain (false);
		Config->set_save_history (true);
		Config->set_input_auto_connect (ManualConnect);
		Config->set_port_resampler_quality (17);
		auto engine = AudioEngine::create ();
		check (!!engine->set_backend ("None (Dummy)", "Unit-Test", ""), "Dummy missing");
		check (!engine->set_device_name ("Sine Wave 1K, 1/3 Oct") && !engine->set_sample_rate (48000)
		       && !engine->set_buffer_size (256) && !engine->start (), "Cannot start Dummy");
		BusProfile profile;
		profile.master_out_channels = 2;
		s = new Session (*engine, "/job/Base", stage == "reopen" ? "Retry" : "Base", stage == "seed" ? &profile : nullptr);
		engine->set_session (s);
		exercise (*s, mode, stage);
		cout << "PASS " << stage << endl;
	} catch (const exception& e) {
		cerr << "Pending guard: " << e.what () << endl;
		rc = 1;
	}
	if (s) {
		SessionUtils::unload_session (s);
	}
	SessionUtils::cleanup ();
	return rc;
}
