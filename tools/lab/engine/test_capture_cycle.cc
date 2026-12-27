// SPDX-License-Identifier: GPL-3.0-or-later
// Private bwrap fixture only. Omit one JACK process period from the DAW's
// wait API, while the independent microphone observer keeps running normally.
#include <cstdint>
#include <cstdio>
#include <dlfcn.h>
#include <fcntl.h>
#include <jack/jack.h>
#include <sys/mman.h>
#include <unistd.h>

namespace {
auto const next_wait = reinterpret_cast<decltype (&jack_cycle_wait)> (dlsym (RTLD_NEXT, "jack_cycle_wait"));
using Byte = unsigned char;
Byte* request = nullptr;

struct Control {
	Control ()
	{
		if (!next_wait || !access ("/dev/snd", F_OK) || access ("/test/capture.json", R_OK)) return;
		int fd = open ("/test/omit-cycle", O_RDWR | O_NOFOLLOW);
		if (fd < 0) return;
		auto* p = mmap (nullptr, 1, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
		close (fd);
		if (p != MAP_FAILED) request = static_cast<Byte*> (p);
	}

	~Control ()
	{
		if (request) munmap (request, 1);
	}
} control;
}

extern "C" jack_nframes_t
jack_cycle_wait (jack_client_t* client)
{
	auto n = next_wait (client);
	if (n && request && __atomic_load_n (request, __ATOMIC_ACQUIRE) == 1) {
		jack_cycle_signal (client, 0);
		n = next_wait (client);
		__atomic_store_n (request, 2, __ATOMIC_RELEASE);
	}
	return n;
}
