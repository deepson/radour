// SPDX-License-Identifier: GPL-3.0-or-later
// Private probe executable only. No library or user file is modified.
#include <dlfcn.h>
#include <sndfile.h>

namespace ProbeDisk {
enum { Idle, Delay, Fail, Inside, Release, Done, WrongThread, Timeout };
static std::atomic<int> state {Idle}, cycles {0};
static ARDOUR::Session* session = nullptr;
static auto const real_write = reinterpret_cast<decltype (&sf_writef_float)> (dlsym (RTLD_NEXT, "sf_writef_float"));
}

// Interpose exactly the first complete mono punch flush of this process.
// Never wait in the audio callback. Release automatically even if the UI
// observer dies, or if Butler holds a lock needed to advance the engine.
extern "C" __attribute__((visibility("default"))) sf_count_t
sf_writef_float (SNDFILE* file, float const* data, sf_count_t n)
{
	using namespace ProbeDisk;
	int expected = state.load ();
	if (n == 12503 && (expected == Delay || expected == Fail) && state.compare_exchange_strong (expected, Inside)) {
		if (session->engine ().in_process_thread () || !(session->post_transport_work () & ARDOUR::Session::PostTransportStop)) {
			state = WrongThread;
		} else if (expected == Fail) {
			state = Done;
			return 0;
		} else {
			auto const limit = g_get_monotonic_time () + 750000;
			while (state == Inside && g_get_monotonic_time () < limit) {
				g_usleep (100);
			}
			state = state == Release ? Done : Timeout;
		}
	}
	return real_write (file, data, n);
}
