// SPDX-License-Identifier: GPL-3.0-or-later
// Dummy control for the libardour removal path. The full command owner
// and its recovery journal are tested separately by --commit fail-orphans.
#include <atomic>
#include <cerrno>
#include <sys/stat.h>
#include <fstream>
#include <fcntl.h>
#include <unistd.h>
#include <glib/gstdio.h>
#include <glibmm/miscutils.h>
#include <iostream>

#include "common.h"
#include "pbd/memento_command.h"
#include "ardour/location.h"
#include "ardour/audio_port.h"
#include "ardour/audio_track.h"
#include "ardour/audioengine.h"
#include "ardour/audiofilesource.h"
#include "ardour/automation_control.h"
#include "ardour/playlist.h"
#include "ardour/butler.h"
#include "ardour/playlist_factory.h"
#include "ardour/rc_configuration.h"
#include "ardour/session_playlists.h"

using namespace ARDOUR;
using namespace std;

namespace {
#include "preflight_cleanup.inc.h"
void require (bool ok, const char* message)
{
	if (!ok) throw runtime_error (message);
}

template<typename Fn>
void await (Session& s, Fn ready)
{
	auto const deadline = g_get_monotonic_time () + 5000000;
	while (g_get_monotonic_time () < deadline) {
		{
			PBD::Mutex::Lock lock (s.engine ().process_lock ());
			if (ready ()) return;
		}
		g_usleep (1000);
	}
	throw runtime_error ("Dummy did not settle");
}

void settle (Session& s)
{
	auto const end = s.engine ().processed_samples () + 8 * s.get_block_size ();
	await (s, [&] {
		return s.engine ().processed_samples () >= end && s.transport_stopped () && !s.butler ()->transport_work_requested ();
	});
}

shared_ptr<AudioTrack> arm (Session& s, NewTakePreflight* fresh = nullptr)
{
	if (fresh) fresh->begin ();
	auto created = s.new_audio_track (1, 2, nullptr, 1, "Take", PresentationInfo::max_order, Normal, false);
	require (created.size () == 1, "Missing Take");
	auto track = created.front ();
	if (fresh) fresh->remember (track);
	auto io = track->input ();
	require (!io->connect (io->audio (0), "system:capture_5") && s.wait_for_auto_connect (), "Missing input");
	settle (s);
	s.set_control (track->rec_enable_control (), 1, PBD::Controllable::NoGroup);
	await (s, [&] { return track->rec_enable_control ()->get_value () > 0 && s.have_rec_enabled_track (); });
	require (!!track->write_source (0), "Missing write source");
	return track;
}

void disarm (Session& s, AudioTrack& track)
{
	s.disable_record (false, true);
	s.set_control (track.rec_enable_control (), 0, PBD::Controllable::NoGroup);
	await (s, [&] { return !s.have_rec_enabled_track (); });
	auto io = track.input ();
	require (!io->disconnect (io->audio (0), "system:capture_5"), "Disconnect failed");
	settle (s);
}

template<typename Action>
void measured (const string& name, Action action)
{
	ofstream ("observe-orphans") << name;
	action ();
	require (!g_file_test ("observe-orphans", G_FILE_TEST_EXISTS) &&
	         !g_rename ("orphan-state.json", (name + ".json").c_str ()), "Publication observer not called");
}

void remove (Session& s, shared_ptr<AudioTrack> const& track)
{
	auto routes = make_shared<RouteList> ();
	routes->push_back (track);
	s.remove_routes (routes);
}

void guards (Session& s)
{
	auto keeper = s.new_audio_track (1, 2, nullptr, 1, "Keeper", PresentationInfo::max_order, Normal, false).front ();
	NewTakePreflight stale (s);
	stale.begin ();
	stale.remember (keeper);
	require (stale.ready () && !stale.retire (), "Accepted pre-existing track");

	for (string const mode : {"changed", "file", "symlink", "held"}) {
		NewTakePreflight fresh (s);
		auto track = arm (s, &fresh);
		auto const pid = track->playlist ()->id ();
		auto const sid = track->write_source (0)->id ();
		auto const path = track->write_source (0)->path ();
		require (path.find ("/test/Base/interchange/Base/audiofiles/Take-") == 0, "Not a synthetic path");
		disarm (s, *track);
		if (mode == "changed") track->playlist ()->set_name ("Do not detach");
		if (mode == "file") {
			auto fd = ::open (path.c_str (), O_CREAT | O_EXCL | O_WRONLY | O_CLOEXEC, 0600);
			require (fd >= 0 && ::write (fd, "foreign", 7) == 7 && !::close (fd), "Cannot place foreign file");
		}
		if (mode == "symlink") require (!::symlink ("missing", path.c_str ()), "Cannot create dangling symlink");
		remove (s, track);
		require (!fresh.ready () && !fresh.retire (), "Accepted retained track");
		track.reset ();
		settle (s);
		require (fresh.ready (), "Still in use");
		if (mode == "held") {
			require (fresh.retire () && !s.playlists ()->by_id (pid) && !s.source_by_id (sid), "Not retired");
		} else {
			require (!fresh.retire () && s.playlists ()->by_id (pid) && s.source_by_id (sid), "Unsafe detach");
		}
	}
}

void exercise (Session& s, unsigned count, bool cleanup)
{
	s.config.set_default_time_domain (Temporal::AudioTime);
	s.set_session_extents (timepos_t (0), timepos_t (120000));
	require (s.new_audio_track (1, 2, nullptr, 1, "Keeper", PresentationInfo::max_order, Normal, false).size () == 1,
	         "Missing original track");
	// This preexisting empty playlist must survive any targeted cleanup.
	require (!!PlaylistFactory::create (DataType::AUDIO, s, "Keep unused"), "Missing spare playlist");
	settle (s);
	// A default-argument remove_source() clears the whole session history.
	auto range = s.locations ()->session_range_location ();
	auto original = range->name ();
	s.begin_reversible_command ("Rename range");
	auto before = &range->get_state ();
	range->set_name ("Edited range");
	s.commit_reversible_command (new MementoCommand<Location> (*range, before, &range->get_state ()));
	require (s.undo_depth () == 1, "Missing undo control");
	measured ("baseline", [&] { require (!s.save_state (""), "Initial save failed"); });
	auto saves = make_shared<atomic<unsigned>> (0);
	PBD::ScopedConnection saving;
	s.SessionSaveUnderway.connect_same_thread (saving, [saves] { ++*saves; });
	for (unsigned i = 0; i < count; ++i) {
		NewTakePreflight fresh (s);
		{
			auto track = arm (s, cleanup ? &fresh : nullptr);
			ofstream ("reject-pending") << i;
			measured ("attempt-" + to_string (i), [&] {
				require (!s.try_enable_record_with_pending () && s.record_status () == Disabled && s.transport_stopped ()
				         && track->write_source (0)->empty () && *saves == i + 1
				         && !g_file_test ("reject-pending", G_FILE_TEST_EXISTS), "Unexpected preflight result");
			});
			disarm (s, *track);
			remove (s, track);
		}
		if (cleanup) {
			if (!fresh.ready ()) cout << "Deferred " << i << endl;
			await (s, [&] { return fresh.ready (); });
			require (fresh.retire (), "Cleanup refused");
		}
		// Once the caller has released every reference, allow the engine
		// and disk worker to complete the deferred graph changes.
		settle (s);
		require (s.naudiotracks () == 1, "Temporary route survived");
	}
	require (s.undo_depth () == 1, "Lost pre-existing history");
	s.undo (1);
	require (range->name () == original, "Cannot undo pre-existing edit");
	s.redo (1);
	require (range->name () == "Edited range", "Cannot redo pre-existing edit");
	measured ("settled", [&] { require (!s.save_state (""), "Cannot save after failures"); });
	auto track = arm (s);
	measured ("success", [&] { require (s.try_enable_record_with_pending (), "Retry refused"); });
	settle (s);
	s.request_roll ();
	await (s, [&] { return s.actively_recording () && s.transport_sample () >= 8192; });
	s.request_stop ();
	await (s, [&] { return s.transport_stopped () && !s.butler ()->transport_work_requested ()
	                       && track->playlist ()->n_regions () == 1; });
	disarm (s, *track);
	require (!s.capture_write_errors () && !s.save_capture_state (), "Cannot save retry");
}
} // namespace

int main (int argc, char** argv)
{
	if (argc != 3 || Glib::get_current_dir () != "/test" || !ifstream (".synthetic-orphans")) return 2;
	string const stage = argv[1];
	if (stage != "create" && stage != "control" && stage != "reload" && stage != "guards") return 2;
	// Deliberate rename errors are checked by the Python runner.
	SessionUtils::init ();
	Session* s = nullptr;
	int rc = 0;
	try {
		Config->set_setup_sidechain (false);
		Config->set_input_auto_connect (ManualConnect);
		auto engine = AudioEngine::create ();
		require (!!engine->set_backend ("None (Dummy)", "Unit-Test", ""), "Dummy missing");
		require (!engine->set_device_name ("Sine Wave 1K, 1/3 Oct") && !engine->set_sample_rate (48000)
		         && !engine->set_buffer_size (256) && !engine->start (), "Cannot start Dummy");
		BusProfile profile;
		profile.master_out_channels = 2;
		s = new Session (*engine, "/test/Base", "Base", stage != "reload" ? &profile : nullptr);
		engine->set_session (s);
		if (stage == "guards") {
			guards (*s);
		} else if (stage != "reload") {
			exercise (*s, stoul (argv[2]), stage == "create");
		} else {
			settle (*s);
			measured ("reload", [&] { require (!s->save_state (""), "Reload save failed"); });
		}
		cout << "PASS " << stage << endl;
	} catch (const exception& e) {
		cerr << "Orphan probe: " << e.what () << endl;
		rc = 1;
	}
	if (s) SessionUtils::unload_session (s);
	SessionUtils::cleanup ();
	return rc;
}
