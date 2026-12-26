// SPDX-License-Identifier: GPL-3.0-or-later
// Run with test_playlist_edits.py on a fresh synthetic session only.
#include <algorithm>
#include <atomic>
#include <fstream>
#include <iostream>
#include <stdexcept>
#include <vector>

#include "pbd/playback_buffer.h"
#include "pbd/stateful_diff_command.h"
#include "ardour/audio_track.h"
#include "ardour/audioengine.h"
#include "ardour/audiofilesource.h"
#include "ardour/audioregion.h"
#include "ardour/automation_control.h"
#include "ardour/butler.h"
#include "ardour/disk_reader.h"
#include "ardour/playlist.h"
#include "ardour/session.h"
#include "common.h"

using namespace ARDOUR;

namespace {
using Clips = std::vector<std::shared_ptr<AudioRegion>>;

void
check (bool condition, const char* message)
{
	if (!condition) {
		throw std::runtime_error (message);
	}
}

template<class Predicate>
void
wait_until (Predicate ready, const char* message)
{
	const auto deadline = g_get_monotonic_time () + 4000000;
	while (!ready ()) {
		check (g_get_monotonic_time () < deadline, message);
		g_usleep (500);
	}
}

std::atomic<unsigned> callbacks {0};

void
cycles ()
{
	auto const before = callbacks.load ();
	wait_until ([&] { return callbacks.load () - before >= 3; }, "Dummy stopped processing");
}

/* Read without advancing playback. Protected member pointers avoid a test
 * hook in the engine and require no downcasts to the access classes. */
struct TrackAccess : AudioTrack {
	static auto reader () { return &TrackAccess::_disk_reader; }
};
struct ReaderAccess : DiskReader {
	static auto buffers () { return &ReaderAccess::channels; }
};

void
wait_for_scan (Session& session, AudioTrack& track)
{
	auto reader = track.*TrackAccess::reader ();
	wait_until ([&] {
		PBD::Mutex::Lock lock (session.engine ().process_lock ());
		return !session.butler ()->playlist_scan_pending () && !reader->playlist_edit_pending () &&
		       !track.pending_overwrite () && !session.butler ()->transport_work_requested ();
	}, "Playlist scan did not drain");
}

void
check_playback (Session& session, AudioTrack& track, const AudioRegion& clip)
{
	cycles ();
	wait_for_scan (session, track);
	PBD::Mutex::Lock lock (session.engine ().process_lock ());
	check (session.transport_stopped () && session.transport_sample () == clip.first_sample (), "Wrong transport position");
	auto reader = track.*TrackAccess::reader ();
	auto buffers = ((*reader).*ReaderAccess::buffers ()).reader ();
	check (buffers->size () == 2, "Expected stereo reader");
	constexpr size_t n = 4800;
	for (unsigned channel = 0; channel < 2; ++channel) {
		std::vector<Sample> actual (n), expected (n), mix (n), gain (n);
		check (clip.read_at (expected.data (), mix.data (), gain.data (), clip.first_sample (), n, channel) == n,
		       "Short reference read");
		check (*std::max_element (expected.begin (), expected.end ()) > .01f, "Silent reference");
		check (buffers->at (channel)->rbuf->read (actual.data (), n, false) == n, "Short playback read");
		check (actual == expected, "Playback buffer differs from edited region");
	}
}

void
edit (const Clips& clips)
{
	for (auto const& clip : clips) {
		/* Fail the old code before Pool::alloc triggers fatal shutdown. */
		check (SessionEvent::pool_available () >= 32, "SessionEvent pool nearly exhausted by playlist edits");
		clip->set_fade_in (FadeFast, 320);
		clip->set_fade_out (FadeLinear, 550);
		clip->set_envelope_active (true);
		clip->envelope ()->add (timepos_t (samplepos_t (160)), .7, false, false);
		clip->set_scale_amplitude (.8f);
	}
}

/* Hold a synthetic source so the butler cannot finish its first read.
 * Submit another change and require a second, distinct handoff. */
void
during_overwrite (Session& session, AudioTrack& track, const AudioRegion& clip)
{
	auto source = clip.audio_source ();
	Source::WriterLock block_read (source->mutex ());
	track.playlist_modified ();
	wait_until ([&] { return track.pending_overwrite (); }, "First overwrite missing");
	track.playlist_modified ();
	cycles ();
	check (session.butler ()->playlist_scan_pending () && (track.*TrackAccess::reader ())->playlist_edit_pending (),
	       "Second edit consumed while the butler was busy");
	{
		PBD::Mutex::Lock lock (session.engine ().process_lock ());
		block_read.release ();
		wait_until ([&] { return !track.pending_overwrite (); }, "First overwrite stuck");
		block_read.acquire ();
	}
	wait_until ([&] { return track.pending_overwrite (); }, "Edit lost during overwrite");
	block_read.release ();
	check_playback (session, track, clip);
}

void
history (Session& session, AudioTrack& track, const Clips& clips)
{
	const auto depth = session.undo_depth ();
	session.begin_reversible_command ("Clip gain");
	for (auto const& clip : clips) {
		clip->clear_changes ();
		clip->set_scale_amplitude (.4f);
		session.add_command (new PBD::StatefulDiffCommand (clip));
	}
	session.commit_reversible_command ();
	auto verify = [&] (float value, unsigned undo, unsigned redo) {
		check (session.undo_depth () == undo && session.redo_depth () == redo, "Wrong history depth");
		for (auto const& clip : clips) {
			check (clip->scale_amplitude () == value, "Incorrect gain after history change");
		}
		check_playback (session, track, *clips.front ());
	};
	verify (.4f, depth + 1, 0);
	session.undo (1);
	verify (.8f, depth, 1);
	session.redo (1);
	verify (.4f, depth + 1, 0);
}

/* Keep the feedback slot small and disconnect under the process lock,
 * including on failure. Only atomic reads and counters run in the slot. */
struct CaptureWatch {
	explicit CaptureWatch (Session& s, AudioTrack& track)
		: session (s), reader (track.*TrackAccess::reader ())
	{
		Session::SendFeedback.connect_same_thread (feedback, [this] {
			if (session.actively_recording ()) {
				++recording_cycles;
				if (!reader->playlist_edit_pending () || !session.butler ()->playlist_scan_pending () || reader->pending_overwrite ()) {
					lost = true;
				}
			}
		});
	}

	~CaptureWatch ()
	{
		PBD::Mutex::Lock lock (session.engine ().process_lock ());
		feedback.disconnect ();
	}

	Session& session;
	std::shared_ptr<DiskReader> reader;
	std::atomic<unsigned> recording_cycles {0};
	std::atomic<bool> lost {false};
	PBD::ScopedConnection feedback;
};

void
capture (Session& session, AudioTrack& track, const Clips& clips)
{
	session.set_all_tracks_record_enabled (true);
	wait_until ([&] { return track.rec_enable_control ()->get_value () > 0; }, "Track did not arm");
	cycles ();
	auto left = track.write_source (0);
	auto right = track.write_source (1);
	check (left && right && left != right, "Missing stereo recording sources");
	std::atomic<bool> complete {false}, retained {false};
	PBD::ScopedConnection connection;
	session.RecordPassCompleted.connect_same_thread (connection, [&] {
		/* Still in non_realtime_stop. Check before re-publishing, so
		 * a fresh edit here cannot mask a prematurely consumed one. */
		retained = session.butler ()->playlist_scan_pending () && (track.*TrackAccess::reader ())->playlist_edit_pending ();
		track.playlist_modified ();
		complete = true;
	});
	session.maybe_enable_record (false);
	wait_for_scan (session, track);
	CaptureWatch watch (session, track);
	{
		/* Deliver StartRoll in the very block that first sees the edit. */
		PBD::Mutex::Lock lock (session.engine ().process_lock ());
		track.playlist_modified ();
		session.request_roll ();
	}
	wait_until ([&] {
		PBD::Mutex::Lock lock (session.engine ().process_lock ());
		return session.actively_recording () && session.transport_sample () >= 4096;
	}, "Recording did not start");
	edit (clips);
	cycles ();
	check (session.actively_recording () && !track.pending_overwrite (), "Unexpected overwrite during recording");
	session.request_stop ();
	wait_until ([&] {
		PBD::Mutex::Lock lock (session.engine ().process_lock ());
		return complete && session.transport_stopped ();
	}, "Capture did not finish");
	cycles ();
	check (watch.recording_cycles >= 3 && !watch.lost, "Scan taken during active recording");
	check (retained, "Edit missing at end of record pass");
	wait_for_scan (session, track);
	check (track.playlist ()->n_regions () == clips.size () + 1, "Missing take");
	check (left->length ().samples () > 0 && left->length () == right->length (), "Invalid capture length");
	check (session.save_state ("Base") == 0, "Cannot save take");
	std::cout << "CAPTURE " << left->length ().samples () << std::endl;
}

/* Reproduce a writer paused between marking its reader and publishing
 * the session flag. With no wakeup, idle callbacks must skip the scan. */
void
idle_cycles (Session& session, AudioTrack& track)
{
	auto reader = track.*TrackAccess::reader ();
	wait_for_scan (session, track);
	{
		PBD::Mutex::Lock lock (session.engine ().process_lock ());
		track.playlist_modified ();
		check (session.butler ()->take_playlist_scan (), "Missing session hint");
	}
	cycles ();
	check (reader->playlist_edit_pending (), "Idle callback scanned the reader");
	session.butler ()->request_playlist_scan ();
	wait_for_scan (session, track);
}

/* Let an entire scan finish on the old route list. Adding the track
 * must re-arm the session even with no further playlist notification. */
std::shared_ptr<AudioTrack>
publish_track (Session& session)
{
	RouteList routes;
	AudioTrackList tracks;
	check (session.new_audio_routes_tracks_bulk (routes, tracks, 2, 2, nullptr, 1, "Double", PresentationInfo::max_order)
	       && tracks.size () == 1, "Could not prepare second reader");
	auto track = tracks.front ();
	auto reader = (*track).*TrackAccess::reader ();
	cycles ();
	{
		PBD::Mutex::Lock lock (session.engine ().process_lock ());
		track->playlist_modified ();
		check (session.butler ()->playlist_scan_pending (), "Edit did not wake session");
	}
	cycles ();
	wait_until ([&] { return !session.butler ()->playlist_scan_pending (); }, "Unpublished reader kept scan active");
	check (reader->playlist_edit_pending (), "Edit consumed before track was added");
	session.add_routes (routes, false, false, PresentationInfo::max_order);
	wait_for_scan (session, *track);
	return track;
}

void
exercise (Session& session, unsigned count, std::string const& mode)
{
	PBD::ScopedConnection feedback;
	Session::SendFeedback.connect_same_thread (feedback, [] { ++callbacks; });
	auto track = std::dynamic_pointer_cast<AudioTrack> (session.route_by_name ("Anna"));
	check (track && session.naudiotracks () == 1 && session.sample_rate () == 48000, "Bad fixture");
	Clips clips;
	const auto regions = track->playlist ()->region_list ();
	for (auto const& region : *regions) {
		auto clip = std::dynamic_pointer_cast<AudioRegion> (region);
		check (clip && clip->length_samples () == 4800, "Unexpected region");
		clips.push_back (clip);
	}
	check (clips.size () == count && count >= 64 && count <= 10000, "Unexpected fixture size");
	check (mode == "running" || count == 96, "Only the running case accepts larger fixtures");
	if (mode == "capture") {
		capture (session, *track, clips);
		return;
	}
	std::shared_ptr<AudioTrack> second;
	if (mode == "held") {
		idle_cycles (session, *track);
		second = publish_track (session);
		check (!second->use_playlist (DataType::AUDIO, track->playlist (), false), "Cannot share playlist");
		cycles ();
	}
	session.request_locate (clips.front ()->first_sample (), true, MustStop);
	wait_until ([&] {
		PBD::Mutex::Lock lock (session.engine ().process_lock ());
		return session.transport_stopped () && session.transport_sample () == clips.front ()->first_sample ();
	}, "Locate failed");
	check_playback (session, *track, *clips.front ());

	std::atomic<unsigned> changes {0};
	PBD::ScopedConnection connection;
	track->playlist ()->ContentsChanged.connect_same_thread (connection, [&] { ++changes; });
	if (mode == "held") {
		/* Test thread only. No callback can drain pending events in this window. */
		PBD::Mutex::Lock lock (session.engine ().process_lock ());
		check (!session.timecode_transmission_suspended (), "Unexpected initial timecode state");
		session.request_suspend_timecode_transmission ();
		auto const available = SessionEvent::pool_available ();
		edit (clips);
		check (SessionEvent::pool_available () == available, "Unexpected events in stopped queue");
	} else {
		check (mode == "running", "Unknown mode");
		edit (clips);
	}
	check (changes == 9 * count, "Lost playlist notifications");
	connection.disconnect ();
	check_playback (session, *track, *clips.front ());
	if (mode == "held") {
		check (session.timecode_transmission_suspended (), "Lost queued timecode event");
		session.request_resume_timecode_transmission ();
		check_playback (session, *second, *clips.front ());
		check (!session.timecode_transmission_suspended (), "Timecode did not resume");
		history (session, *track, clips);
		during_overwrite (session, *track, *clips.front ());
	}
}
} // namespace

int
main (int argc, char** argv)
{
	if (argc != 4 || !std::ifstream (std::string (argv[1]) + "/.dawlab-stop-probe")) {
		return 2;
	}
	SessionUtils::init ();
	Session* session = SessionUtils::load_session (argv[1], "Base");
	int rc = 0;
	try {
		exercise (*session, std::stoul (argv[2]), argv[3]);
		std::cout << "PASS " << argv[3] << " " << argv[2] << std::endl;
	} catch (std::exception const& error) {
		std::cerr << error.what () << std::endl;
		rc = 1;
	}
	SessionUtils::unload_session (session);
	SessionUtils::cleanup ();
	return rc;
}
