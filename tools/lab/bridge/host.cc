// SPDX-License-Identifier: GPL-3.0-or-later
#include "protocol.h"
#include "ardour/ladspa.h"

#include <cerrno>
#include <cmath>
#include <csignal>
#include <cstdlib>
#include <dlfcn.h>
#include <filesystem>
#include <sys/prctl.h>
#include <unistd.h>
#include <vector>

namespace {

using namespace Bridge;

template<typename Packet>
bool
transfer (int fd, Packet& packet, size_t left = sizeof (Packet))
{
	if (left > sizeof packet) {
		return false;
	}
	char* pos = reinterpret_cast<char*> (&packet);
	while (left) {
		const ssize_t n = fd == STDIN_FILENO ? read (fd, pos, left) : write (fd, pos, left);
		if (n < 0 && errno == EINTR) {
			continue;
		}
		if (n <= 0) {
			return false;
		}
		left -= n;
		pos += n;
	}
	return true;
}

bool
compatible (const LADSPA_Descriptor* d)
{
	return d && d->Label && !std::strcmp (d->Label, "dawlab_gain") &&
	       d->instantiate && d->connect_port && d->run && d->cleanup &&
	       d->PortCount == 3 && d->PortDescriptors &&
	       d->PortDescriptors[0] == (LADSPA_PORT_AUDIO | LADSPA_PORT_INPUT) &&
	       d->PortDescriptors[1] == (LADSPA_PORT_AUDIO | LADSPA_PORT_OUTPUT) &&
	       d->PortDescriptors[2] == (LADSPA_PORT_CONTROL | LADSPA_PORT_INPUT);
}

// Keep the connected memory valid from activation through deactivation.
struct Node {
	LADSPA_Handle effect;
	Audio in, gain, out;
};

bool
process (const LADSPA_Descriptor& d, Node& node, const uint32_t* controls)
{
	auto& [effect, in, gain, out] = node;
	out.fill (0);
	for (unsigned i = 0; i < frames; ++i) {
		gain[i] = decode (controls[i]);
		if (!std::isfinite (in[i]) || !(gain[i] >= 0 && gain[i] <= 4)) {
			return false;
		}
	}
	// A packet can span several LV2 calls. Preserve their exact control
	// boundaries even if the host automates gain one sample at a time.
	for (unsigned first = 0; first < frames;) {
		unsigned end = first + 1;
		while (end < frames && gain[end] == gain[first]) {
			++end;
		}
		d.connect_port (effect, 0, &in[first]);
		d.connect_port (effect, 1, &out[first]);
		d.connect_port (effect, 2, &gain[first]);
		d.run (effect, end - first);
		first = end;
	}
	return true;
}

int
serve (const LADSPA_Descriptor* d)
{
	Request req;
	if (!compatible (d) || !transfer (STDIN_FILENO, req, request_size (1))) {
		return 2;
	}
	const uint32_t rate = le32toh (req.id[1]);
	const uint32_t tag = le32toh (req.id[0]);
	const unsigned count = tag == request_v1 ? 1 : (tag & 0xff);
	if (rate == 0 || count == 0 || count > max_nodes || req.id != header (request_tag (count), rate, 0)) {
		return 3;
	}

	std::vector<Node> nodes (count);
	int result = 0;
	for (auto& node : nodes) {
		node.effect = d->instantiate (d, rate);
		if (!node.effect) {
			result = 4;
			break;
		}
		d->connect_port (node.effect, 0, node.in.data ());
		d->connect_port (node.effect, 1, node.out.data ());
		d->connect_port (node.effect, 2, node.gain.data ());
		if (d->activate) {
			d->activate (node.effect);
		}
	}

	Reply reply {};
	reply.id = header (reply_tag (count), rate, 0);
	uint64_t last = 0;
	while (!result && transfer (STDOUT_FILENO, reply) && transfer (STDIN_FILENO, req, request_size (count))) {
		const uint64_t seq = (uint64_t (le32toh (req.id[3])) << 32) | le32toh (req.id[2]);
		if (seq <= last || req.id != header (tag, rate, seq)) {
			result = 5;
			break;
		}
		for (unsigned i = 0; i < frames; ++i) {
			nodes.front ().in[i] = decode (req.samples[i]);
		}
		for (unsigned n = 0; n < count; ++n) {
			if (n > 0) {
				nodes[n].in = nodes[n - 1].out;
			}
			if (!process (*d, nodes[n], req.gain[n])) {
				result = 5;
				break;
			}
		}
		if (result) {
			break;
		}
		for (unsigned i = 0; i < frames; ++i) {
			reply.samples[i] = encode (nodes.back ().out[i]);
		}
		reply.id = header (reply_tag (count), rate, seq);
		last = seq;
	}
	for (auto& node : nodes) {
		if (!node.effect) {
			break;
		}
		if (d->deactivate) {
			d->deactivate (node.effect);
		}
		d->cleanup (node.effect);
	}
	return result;
}

} // namespace

int
main (int argc, char** argv)
{
	// Bind lifetime to the supervisor, including a parent death before prctl.
	if (argc != 2 || prctl (PR_SET_PDEATHSIG, SIGKILL) ||
	    getppid () != std::strtol (argv[1], nullptr, 10) ||
	    prctl (PR_SET_DUMPABLE, 0) || prctl (PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0)) {
		return 1;
	}
	// Resolve against the executable, independent of the working directory,
	// LADSPA_PATH and interposed dlopen implementations.
	std::error_code error;
	const auto exe = std::filesystem::read_symlink ("/proc/self/exe", error);
	if (error || !exe.is_absolute ()) {
		return 2;
	}
	void* module = dlopen ((exe.parent_path () / "gain.so").c_str (), RTLD_NOW | RTLD_LOCAL);
	if (!module) {
		return 2;
	}
	auto entry = reinterpret_cast<LADSPA_Descriptor_Function> (dlsym (module, "ladspa_descriptor"));
	const int rc = serve (entry ? entry (0) : nullptr);
	dlclose (module);
	return rc;
}
