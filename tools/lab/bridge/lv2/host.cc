// SPDX-License-Identifier: GPL-3.0-or-later
// Private LV2 host. Only the pinned stereo ACE Compressor is executable.
#include "ace.h"
#include <ace_image.h>
#include <lv2/core/lv2.h>
#include <lv2/state/state.h>

#include <algorithm>
#include <cerrno>
#include <cmath>
#include <csignal>
#include <cstdio>
#include <cstdlib>
#include <dlfcn.h>
#include <fcntl.h>
#include <sys/mman.h>
#include <sys/prctl.h>
#include <unistd.h>

namespace {
using namespace Ace;
using Bridge::decode;
using Bridge::encode;

bool
transfer (int fd, void* buffer, size_t count, bool writing)
{
	char* p = static_cast<char*> (buffer);
	while (count) {
		const auto n = writing ? write (fd, p, count) : read (fd, p, count);
		if (n < 0 && errno == EINTR) {
			continue;
		}
		if (n <= 0) {
			return false;
		}
		p += n;
		count -= n;
	}
	return true;
}

void*
open_ace ()
{
	// The build pins the plugin image before embedding it. No user paths,
	// LV2 discovery, UI features or arbitrary URIs enter the child.
	const int fd = memfd_create ("d6-ace", MFD_ALLOW_SEALING | MFD_CLOEXEC);
	if (fd < 0) {
		return nullptr;
	}
	void* module = nullptr;
	if (transfer (fd, ace_image, sizeof ace_image, true) &&
	    !fcntl (fd, F_ADD_SEALS, F_SEAL_WRITE | F_SEAL_GROW | F_SEAL_SHRINK | F_SEAL_SEAL)) {
		char path[64];
		std::snprintf (path, sizeof path, "/proc/self/fd/%d", fd);
		module = dlopen (path, RTLD_LOCAL | RTLD_NOW);
	}
	close (fd);
	return module;
}

struct Effect {
	const LV2_Descriptor& d;
	const uint32_t rate;
	LV2_Handle handle = nullptr;
	float ctl[Left] {};
	Channel audio[5] {};
	unsigned total = 0, received = 0, returned = 0;
	uint64_t block_id = 0;
	const LV2_Feature* features[1] {};

	Effect (const LV2_Descriptor& d, uint32_t rate) : d (d), rate (rate) {}

	void close ()
	{
		if (handle) {
			d.deactivate (handle);
			d.cleanup (handle);
			handle = nullptr;
		}
	}

	~Effect () { close (); }

	void connect ()
	{
		for (unsigned p = Left; p <= OutRight; ++p) {
			d.connect_port (handle, p, audio[p - Left].data ());
		}
	}

	bool start ()
	{
		// New instance, including makeup smoothing that activate alone
		// does not reset. This ACE binary needs no bundle resources.
		close ();
		handle = d.instantiate (&d, rate, "/", features);
		if (!handle) {
			return false;
		}
		for (unsigned k = 0; k < std::size (knobs); ++k) {
			ctl[knobs[k]] = defaults[k];
		}
		for (unsigned p = 0; p < Left; ++p) {
			d.connect_port (handle, p, &ctl[p]);
		}
		connect ();
		d.activate (handle);
		return true;
	}

	bool render (const Bridge::Request& r, Bridge::Reply& reply, bool first)
	{
		const auto& plane = r.gain[0];
		const float n = decode (plane[Total]);
		const float at = decode (plane[Offset]);
		const float fetch = decode (plane[Fetch]);
		const float cold = decode (plane[Cold]);
		if (decode (r.samples[footer]) != marker || decode (plane[Signature]) != marker ||
		    !(n >= 1 && n <= max_call && n == std::floor (n)) ||
		    !(at >= 0 && at < n && at == std::floor (at)) ||
		    !(cold == 0 || cold == 1) || !(fetch == 0 || fetch == 1)) {
			return false;
		}
		uint64_t id = 0;
		for (unsigned k = 0; k < words; ++k) {
			const auto v = decode (plane[BlockID + k]);
			if (!(v >= 0 && v <= 65535 && v == std::floor (v))) {
				return false;
			}
			id |= uint64_t (v) << (16 * k);
		}
		if (at == 0 && !fetch) {
			block_id = id;
		} else if (block_id != id) {
			return false;
		}
		for (unsigned k = 0; k < words; ++k) {
			reply.samples[ack_id + k] = encode (word (block_id, k));
		}
#ifdef D6_TEST_FAULT
		// Only in separate test peers. Fail inside a fragmented request.
		if (id == 137 && at == frames && !fetch) {
			if constexpr (D6_TEST_FAULT == 0) {
				reply.samples[ack_id] = encode (138);
			} else {
				std::raise (D6_TEST_FAULT);
			}
		}
#endif
		reply.samples[footer + 3] = encode (marker);
		if (fetch) {
			if (n != total || received != total || at != returned || !returned || cold) {
				return false;
			}
		} else {
			if (at == 0) {
				if (returned != total || (first && !cold) || (!first && cold && !start ())) {
					return false;
				}
				total = unsigned (n);
				received = returned = 0;
			} else if (at != received || n != total || cold) {
				return false;
			}
			for (unsigned k = 0; k < std::size (knobs); ++k) {
				const float value = decode (plane[KnobBase + k]);
				if (!valid (k, value) || (received && ctl[knobs[k]] != value)) {
					return false;
				}
				ctl[knobs[k]] = value;
			}
			const unsigned count = std::min (frames, total - received);
			for (unsigned i = 0; i < count; ++i) {
				audio[0][received + i] = decode (r.samples[i]);
				audio[1][received + i] = decode (r.samples[frames + i]);
				audio[2][received + i] = decode (plane[i]);
				for (unsigned c = 0; c < 3; ++c) {
					if (!(std::abs (audio[c][received + i]) <= 16.f)) {
						return false;
					}
				}
			}
			received += count;
			if (received != total) {
				reply.samples[footer + 4] = encode (-1);
				return true;
			}
			d.run (handle, total);
		}
		const unsigned count = std::min (frames, total - returned);
		for (unsigned i = 0; i < count; ++i) {
			reply.samples[i] = encode (audio[3][returned + i]);
			reply.samples[frames + i] = encode (audio[4][returned + i]);
		}
		for (unsigned i = 0; i < 3; ++i) {
			reply.samples[footer + i] = encode (ctl[Reduction + i]);
		}
		reply.samples[footer + 4] = encode (returned);
		returned += count;
		return true;
	}
};

int
serve (const LV2_Descriptor& d)
{
	Bridge::Request req;
	if (!transfer (STDIN_FILENO, &req, Bridge::request_size (1), false)) {
		return 2;
	}
	const uint32_t rate = le32toh (req.id[1]);
	const auto tag = Bridge::request_tag (1);
	if ((rate != 44100 && rate != 48000) || req.id != Bridge::header (tag, rate, 0)) {
		return 3;
	}
	Effect fx (d, rate);
	if (!fx.start ()) {
		return 4;
	}
	Bridge::Reply reply {};
	uint64_t last = 0;
	for (;;) {
		reply.id = Bridge::header (Bridge::reply_tag (1), rate, last);
		if (!transfer (STDOUT_FILENO, &reply, sizeof reply, true) ||
		    !transfer (STDIN_FILENO, &req, Bridge::request_size (1), false)) {
			return 0;
		}
		std::fill_n (reply.samples, Bridge::frames, 0);
		const auto seq = (uint64_t (le32toh (req.id[3])) << 32) | le32toh (req.id[2]);
		if (seq <= last || req.id != Bridge::header (tag, rate, seq) || !fx.render (req, reply, !last)) {
			return 5;
		}
		last = seq;
	}
}

} // namespace

int main (int argc, char** argv)
{
	if (argc != 2 || prctl (PR_SET_PDEATHSIG, SIGKILL) ||
	    getppid () != std::strtol (argv[1], nullptr, 10) ||
	    prctl (PR_SET_DUMPABLE, 0) || prctl (PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0)) {
		return 1;
	}
	auto module = open_ace ();
	if (!module) {
		return 2;
	}
	auto entry = reinterpret_cast<LV2_Descriptor_Function> (dlsym (module, "lv2_descriptor"));
	int rc = 2;
	if (entry) {
		const auto d = entry (1);
		if (d && d->URI && !std::strcmp (d->URI, uri) && d->instantiate && d->connect_port &&
		    d->activate && d->run && d->deactivate && d->cleanup &&
		    (!d->extension_data || !d->extension_data (LV2_STATE__interface))) {
			rc = serve (*d);
		}
	}
	dlclose (module);
	return rc;
}
