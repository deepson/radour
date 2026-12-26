// SPDX-License-Identifier: GPL-3.0-or-later
// Linux test executable only. Built with -fno-access-control against the
// matching configured tree so we can suspend AutoConnect before enqueueing.
#include <atomic>
#include <fstream>
#include <iostream>
#include <stdexcept>

#include "ardour/audio_track.h"
#include "ardour/audioengine.h"
#include "common.h"

using namespace ARDOUR;

namespace {

void
check (bool ok, const char* message)
{
	if (!ok) {
		throw std::runtime_error (message);
	}
}

/* Session::auto_connect_thread_run waits on this condition and locks
 * this mutex before draining requests. Wakeups on enqueue use trylock.
 * Never take the process lock to delay an engine callback. */
struct HoldAutoConnect {
	explicit HoldAutoConnect (Session& s)
		: session (s)
	{
		check (pthread_mutex_lock (&session._auto_connect_mutex) == 0, "Cannot hold AutoConnect");
	}

	~HoldAutoConnect ()
	{
		pthread_cond_signal (&session._auto_connect_cond);
		pthread_mutex_unlock (&session._auto_connect_mutex);
	}

	Session& session;
};

std::atomic<unsigned> cycles {0};
std::atomic<bool> allowed_rt {false};

void
snapshots (Session& session)
{
	check (session.naudiotracks () == 0 && session.master_out (), "Expected empty stereo session");
	check (session.wait_for_auto_connect (1000), "Session did not become ready");

	PBD::ScopedConnection feedback;
	Session::SendFeedback.connect_same_thread (feedback, [&session] {
		if (session.wait_for_auto_connect (0)) {
			allowed_rt = true;
		}
		++cycles;
	});

	/* All signals use a local test fixture. Keep the counters alive even
	 * if a failed assertion unwinds while the worker is running. */
	struct Watch {
		std::atomic<unsigned> changes {0};
		std::atomic<unsigned> other_notifications {0};
		std::atomic<bool> premature {false};
	};
	auto watch = std::make_shared<Watch> ();
	PBD::ScopedConnection changed;
	{
		HoldAutoConnect hold (session);
		auto tracks = session.new_audio_track (2, 2, nullptr, 1, "Anna", PresentationInfo::max_order, Normal, true);
		check (tracks.size () == 1, "Cannot create track");
		tracks.front ()->output ()->changed.connect_same_thread (changed, [watch, &session] (IOChange) {
			/* IO::connect emits synchronously in AutoConnect. A later
			 * IO::connection_change from the backend also emits "changed"
			 * and may legitimately arrive after both connections are ready. */
			if (!pthread_equal (pthread_self (), session._auto_connect_thread)) {
				++watch->other_notifications;
				return;
			}
			if (!session._auto_connect_pending.load () || session.wait_for_auto_connect (0)) {
				watch->premature = true;
			}
			++watch->changes;
		});
		check (!session.wait_for_auto_connect (0), "Queued work reported ready");
		check (!session.wait_for_auto_connect (20), "Timeout reported success");
		check (session.save_state ("") == 0, "Cannot save early snapshot");
		std::cout << "SAVED before AutoConnect" << std::endl;

		auto const before = cycles.load ();
		check (session.save_state_after_auto_connect ("Blocked") != 0, "Saved before AutoConnect");
		check (cycles.load () > before, "Dummy did not advance while waiting");
		std::cout << "REJECTED blocked snapshot" << std::endl;
	}

	check (session.save_state_after_auto_connect ("Connected") == 0, "Cannot save connected snapshot");
	check (session.wait_for_auto_connect (0), "Completed work still pending");
	std::cout << "AutoConnect callbacks " << watch->changes << ", backend notifications " << watch->other_notifications << std::endl;
	check (watch->changes >= 2, "Did not see both synchronous AutoConnect callbacks");
	check (!watch->premature, "Readiness published before both channels connected");
	auto const ready = cycles.load ();
	auto const deadline = g_get_monotonic_time () + 2000000;
	while (cycles.load () - ready < 3) {
		check (g_get_monotonic_time () < deadline, "Dummy stopped processing");
		g_usleep (1000);
	}
	check (!allowed_rt, "AutoConnect wait allowed on process thread");
	std::cout << "SAVED after AutoConnect" << std::endl;
}

} // namespace

int
main (int argc, char** argv)
{
	if (argc != 2 || !std::ifstream (std::string (argv[1]) + "/.export-start-synthetic")) {
		return 2;
	}
	SessionUtils::init ();
	Session* session = SessionUtils::load_session (argv[1], "Base");
	int rc = 0;
	try {
		snapshots (*session);
	} catch (std::exception const& error) {
		std::cerr << error.what () << std::endl;
		rc = 1;
	}
	SessionUtils::unload_session (session);
	SessionUtils::cleanup ();
	return rc;
}
