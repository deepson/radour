// SPDX-License-Identifier: GPL-3.0-or-later
#include "layout.h"
#include "../protocol.h"
#include "ardour/ladspa.h"
#include <effect_image.h> // Generated solely from this directory's compressor.cc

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
using namespace Bridge;
using namespace Voice;
static_assert (frames == payload + 1);

bool
transfer (int fd, void* data, size_t count, bool writing)
{
	auto p = static_cast<char*> (data);
	while (count) {
		const auto n = writing ? write (fd, p, count) : read (fd, p, count);
		if (n < 0 && errno == EINTR) {
			continue;
		}
		if (n <= 0) {
			return false;
		}
		count -= n;
		p += n;
	}
	return true;
}

// The trust boundary is the locally built executable. No filesystem
// plugin path, descriptor index, or module bytes come from the session.
void*
load_fixture ()
{
	const int fd = memfd_create ("d6-compressor", MFD_ALLOW_SEALING | MFD_CLOEXEC);
	if (fd < 0) {
		return nullptr;
	}
	void* module = nullptr;
	if (transfer (fd, effect_image, sizeof effect_image, true) &&
	    !fcntl (fd, F_ADD_SEALS, F_SEAL_WRITE | F_SEAL_GROW | F_SEAL_SHRINK | F_SEAL_SEAL)) {
		char path[64];
		std::snprintf (path, sizeof path, "/proc/self/fd/%d", fd);
		module = dlopen (path, RTLD_LOCAL | RTLD_NOW);
	}
	close (fd);
	return module;
}

bool
matches (const LADSPA_Descriptor* d)
{
	if (!d || d->UniqueID != uid || !d->Label || std::strcmp (d->Label, label) ||
	    d->PortCount != Ports || !d->PortDescriptors || !d->PortRangeHints ||
	    !d->instantiate || !d->connect_port || !d->activate || !d->run || !d->cleanup) {
		return false;
	}
	for (unsigned n = 0; n < Ports; ++n) {
		const auto direction = n == Output || n == Peak ? LADSPA_PORT_OUTPUT : LADSPA_PORT_INPUT;
		const auto type = n < Threshold ? LADSPA_PORT_AUDIO : LADSPA_PORT_CONTROL;
		if (d->PortDescriptors[n] != (type | direction)) {
			return false;
		}
		if (n >= Threshold) {
			const auto& hint = d->PortRangeHints[n];
			if (!LADSPA_IS_HINT_BOUNDED_BELOW (hint.HintDescriptor) ||
			    !LADSPA_IS_HINT_BOUNDED_ABOVE (hint.HintDescriptor) ||
			    hint.LowerBound != (n < Seed ? low[n - Threshold] : 0) ||
			    hint.UpperBound != (n < Seed ? high[n - Threshold] : limit)) {
				return false;
			}
		}
	}
	return true;
}

struct Effect {
	const LADSPA_Descriptor& d;
	LADSPA_Handle h;
	Audio in {}, out {};
	std::array<Audio, controls> params {};
	float seed = 0, peak = 0;
	bool active = false;

	Effect (const LADSPA_Descriptor& d, uint32_t rate)
		: d (d), h (d.instantiate (&d, rate)) {}

	~Effect ()
	{
		if (h) {
			if (active && d.deactivate) {
				d.deactivate (h);
			}
			d.cleanup (h);
		}
	}

	void connect (unsigned i)
	{
		d.connect_port (h, Input, &in[i]);
		d.connect_port (h, Output, &out[i]);
		for (unsigned n = 0; n < controls; ++n) {
			d.connect_port (h, Threshold + n, &params[n][i]);
		}
		d.connect_port (h, Seed, &seed);
		d.connect_port (h, Peak, &peak);
	}

	bool render (const Request& req, Reply& reply)
	{
		const float initial = decode (req.gain[0][payload]);
		if (decode (req.samples[payload]) != marker || decode (req.gain[1][payload]) != uid ||
		    decode (req.gain[2][payload]) != marker ||
		    (!(initial >= 0 && initial <= limit) && !(initial == keep && active))) {
			return false;
		}
		for (unsigned i = 0; i < payload; ++i) {
			in[i] = decode (req.samples[i]);
			if (!(std::fabs (in[i]) <= limit)) {
				return false;
			}
			for (unsigned n = 0; n < controls; ++n) {
				const float v = decode (req.gain[n][i]);
				if (!(v >= low[n] && v <= high[n])) {
					return false;
				}
				params[n][i] = v;
			}
		}
		if (initial != keep) {
			if (active && d.deactivate) {
				d.deactivate (h);
			}
			seed = initial;
			connect (0);
			d.activate (h);
			active = true;
		}
		for (unsigned i = 0; i < payload;) {
			unsigned end = i + 1;
			while (end < payload && params[0][end] == params[0][i] &&
			       params[1][end] == params[1][i] && params[2][end] == params[2][i]) {
				++end;
			}
			connect (i);
			d.run (h, end - i);
			i = end;
		}
		for (unsigned i = 0; i < payload; ++i) {
			if (!(std::fabs (out[i]) <= limit)) {
				return false;
			}
			reply.samples[i] = encode (out[i]);
		}
		reply.samples[payload] = encode (peak);
		return peak >= 0 && peak <= limit;
	}
};

int
serve (const LADSPA_Descriptor& d)
{
	Request req;
	if (!transfer (STDIN_FILENO, &req, request_size (1), false)) {
		return 2;
	}
	const uint32_t rate = le32toh (req.id[1]);
	const auto tag = request_tag (controls);
	if (rate < 8000 || rate > 192000 || req.id != header (tag, rate, 0)) {
		return 3;
	}
	Effect fx (d, rate);
	if (!fx.h) {
		return 4;
	}
	Reply reply {};
	uint64_t last = 0;
	do {
		reply.id = header (reply_tag (controls), rate, last);
		if (!transfer (STDOUT_FILENO, &reply, sizeof reply, true) ||
		    !transfer (STDIN_FILENO, &req, request_size (controls), false)) {
			return 0;
		}
		const auto seq = (uint64_t (le32toh (req.id[3])) << 32) | le32toh (req.id[2]);
		if (seq <= last || req.id != header (tag, rate, seq) || !fx.render (req, reply)) {
			return 5;
		}
		last = seq;
	} while (true);
}

} // namespace

int main (int argc, char** argv)
{
	if (argc != 2 || prctl (PR_SET_PDEATHSIG, SIGKILL) ||
	    getppid () != std::strtol (argv[1], nullptr, 10) ||
	    prctl (PR_SET_DUMPABLE, 0) || prctl (PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0)) {
		return 1;
	}
	auto module = load_fixture ();
	if (!module) {
		return 2;
	}
	auto entry = reinterpret_cast<LADSPA_Descriptor_Function> (dlsym (module, "ladspa_descriptor"));
	int rc = 2;
	if (entry) {
		const auto d = entry (0);
		if (d && matches (d) && !entry (1)) {
			rc = serve (*d);
		}
	}
	dlclose (module);
	return rc;
}
