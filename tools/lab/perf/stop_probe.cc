// SPDX-License-Identifier: GPL-3.0-or-later
// Standalone probe, linked to the installed engine. Never load a user project.
#include <atomic>
#include <ctime>
#include <fstream>
#include <iostream>
#include <stdexcept>
#include <string>
#include <glib.h>
#include "common.h"
#include "ardour/audio_track.h"
#include "ardour/audiofilesource.h"
#include "ardour/automation_control.h"
#include "ardour/playlist.h"

using namespace ARDOUR;

static gint64
thread_cpu_us ()
{
	struct timespec t;
	if (clock_gettime (CLOCK_THREAD_CPUTIME_ID, &t)) {
		throw std::runtime_error ("Failed to read thread CPU clock");
	}
	return t.tv_sec * 1000000LL + t.tv_nsec / 1000;
}

template <class Predicate>
static void
await (const char* description, Predicate predicate)
{
	const gint64 deadline = g_get_monotonic_time () + 15000000;
	while (!predicate ()) {
		if (g_get_monotonic_time () >= deadline) {
			throw std::runtime_error (description);
		}
		g_usleep (200);
	}
}

static void
measure (Session& session, int n, int repeats, bool peaks, int roll_frames)
{
	auto track = std::dynamic_pointer_cast<AudioTrack> (session.route_by_name ("Anna"));
	if (!track || session.sample_rate () != 48000 || session.naudiotracks () != 1) {
		throw std::runtime_error ("Unexpected session configuration");
	}
	auto playlist = track->playlist ();
	if (playlist->n_regions () != unsigned (n)) {
		throw std::runtime_error ("Wrong initial playlist count");
	}
	session.set_all_tracks_record_enabled (true);
	await ("Cannot arm track", [&] { return track->rec_enable_control ()->get_value () > 0; });
	g_usleep (200000);

	for (int trial = 0; trial <= repeats; ++trial) {
		auto source = track->write_source ();
		if (!source) {
			throw std::runtime_error ("Missing recording source");
		}
		std::atomic<gint64> region {0}, pass {0}, request {0}, peak {0};
		PBD::ScopedConnectionList signals;
		playlist->RegionAdded.connect_same_thread (signals, [&] (std::weak_ptr<Region>) { region = g_get_monotonic_time (); });
		source->PeaksReady.connect_same_thread (signals, [&] { peak = g_get_monotonic_time (); });
		session.RecordPassCompleted.connect_same_thread (signals, [&] { pass = g_get_monotonic_time (); });
		session.SaveSessionRequested.connect_same_thread (signals, [&] (std::string) { request = g_get_monotonic_time (); });

		const auto arm = g_get_monotonic_time ();
		session.maybe_enable_record (false);
		const auto armed = g_get_monotonic_time ();
		const auto start = session.transport_sample ();
		session.request_roll ();
		await ("Recording never reached the requested transport position", [&] {
			return session.actively_recording () && session.transport_sample () >= start + roll_frames;
		});

		const auto stop = g_get_monotonic_time ();
		session.request_stop ();
		await ("No capture or save request", [&] { return pass.load () && request.load (); });

		// Mirror ARDOUR_UI::save_session_at_its_request on this thread. Never
		// block the disk thread from within an observer. No GTK loop here.
		const auto cpu = thread_cpu_us ();
		const auto save = g_get_monotonic_time ();
		if (session.save_state ("Base", true) != 0) {
			throw std::runtime_error ("Pending save failed");
		}
		const auto saved = g_get_monotonic_time ();
		const auto spent = thread_cpu_us () - cpu;
		await ("Still rolling", [&] { return session.transport_stopped (); });
		signals.drop_connections ();
		const int before = n + trial;
		const auto frames = source->length ().samples ();
		if (playlist->n_regions () != unsigned (before + 1) || frames <= 0 ||
		    region < stop || pass < region || request < pass || peak < stop || peak > pass) {
			throw std::runtime_error ("Invalid capture or signal order");
		}
		std::ifstream file (session.path () + "/Base.pending", std::ios::binary | std::ios::ate);
		if (!file || file.tellg () <= 0) {
			throw std::runtime_error ("Missing pending XML");
		}
		std::cout << "TRIAL " << n << ' ' << peaks << ' ' << trial << ' ' << before << ' '
		          << session.get_block_size () << ' ' << frames << ' ' << file.tellg () << ' '
		          << (armed - arm) << ' ' << (region - stop) << ' ' << (peak - stop) << ' '
		          << (pass - stop) << ' ' << (request - stop) << ' ' << (saved - save) << ' '
		          << (saved - stop) << ' ' << spent << std::endl;
		g_usleep (30000);
	}
}

int
main (int argc, char** argv)
{
	if (argc != 6 || !std::ifstream (std::string (argv[1]) + "/.dawlab-stop-probe")) {
		return 2;
	}
	const bool peaks = std::stoi (argv[4]) != 0;
	SessionUtils::init ();
	AudioSource::set_build_peakfiles (peaks);
	AudioSource::set_build_missing_peakfiles (peaks);
	Session* session = SessionUtils::load_session (argv[1], "Base");
	int result = 0;
	try {
		measure (*session, std::stoi (argv[2]), std::stoi (argv[3]), peaks, std::stoi (argv[5]));
	} catch (const std::exception& e) {
		std::cerr << "Benchmark failed: " << e.what () << std::endl;
		result = 1;
	}
	SessionUtils::unload_session (session);
	SessionUtils::cleanup ();
	return result;
}
