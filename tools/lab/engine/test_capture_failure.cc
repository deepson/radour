// SPDX-License-Identifier: GPL-3.0-or-later
// Private JACK fixture only. Fail once, on exactly the punch-sized flush.
// No production hook. The fixture mounts this in the test child alone.
#include <atomic>
#include <dlfcn.h>
#include <sndfile.h>

extern "C" sf_count_t
sf_writef_float (SNDFILE* file, float const* data, sf_count_t count)
{
	static auto const next = reinterpret_cast<decltype (&sf_writef_float)> (dlsym (RTLD_NEXT, "sf_writef_float"));
	static std::atomic<bool> injected {false};
	if (count == 12503 && !injected.exchange (true)) {
#ifdef PARTIAL_CAPTURE
		return next (file, data, 4093);
#else
		return 0;
#endif
	}
	return next (file, data, count);
}
