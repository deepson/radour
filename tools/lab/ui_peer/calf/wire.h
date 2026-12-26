// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once
#include <lv2/ui/ui.h>
#include <sys/socket.h>
#include <unistd.h>
#include <cerrno>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>

namespace calf_ui {
constexpr int channel = 3;
struct Port {
	const char* name;
	float lo, hi, initial;
	bool discrete = false;
};

#ifdef DAWLAB_CALF_DEESSER
#include "deesser/model.h"
#else
constexpr char plugin[] = "http://calf.sourceforge.net/plugins/Compressor";
constexpr char external[] = "urn:dawlab:calf-compressor:external-v1";
constexpr char model[] = "Compressor";
constexpr char slug[] = "compressor";
constexpr char prefix[] = "CALF10";
constexpr unsigned threshold = 10;
// Exact Compressor.ttl pinned by build.py. Entries without names are read-only meters.
constexpr Port inputs[] = {
	{"Bypass", 0, 1, 0, true}, {"Input", 1.f/64, 64, 1},
	{}, {}, {}, {},
	{"Threshold", 0.000976563f, 1, .125f}, {"Ratio", 1, 20, 2},
	{"Attack (ms)", .01f, 2000, 20}, {"Release (ms)", .01f, 2000, 250},
	{"Makeup", 1, 64, 1}, {"Knee", 1, 8, 2.82843f},
	{"Detection", 0, 1, 0, true}, {"Stereo link", 0, 1, 0, true},
	{}, {"Mix", 0, 1, 1}
};
#endif
constexpr unsigned first = 4, end = first + sizeof inputs / sizeof *inputs;
static_assert (end < 32, "control mask overflow");
inline bool valid (unsigned port, float value, bool from_gui) {
	if (port < first || port >= end || !std::isfinite (value)) return false;
	const auto& p = inputs[port - first];
	if (!p.name) return !from_gui;
	return value >= p.lo && value <= p.hi && (!p.discrete || std::trunc (value) == value);
}
inline bool trace () { return getenv ("DAWLAB_CALF_TRACE") != nullptr; }

// One bounded snapshot per direction, on a private SOCK_SEQPACKET pair.
// Audio samples, Atom ports, host pointers and DSP handles never cross this boundary.
enum class Op : uint32_t { ready, update, present, closed };
struct Frame {
	Op op = Op::update;
	uint32_t mask = 0;
	float value[end] {};

	void set (unsigned port, float v) {
		mask |= 1u << port;
		value[port] = v;
	}

	bool send_to (int fd) const {
		return send (fd, this, sizeof *this, MSG_DONTWAIT | MSG_NOSIGNAL) == sizeof *this;
	}

	int read_from (int fd, bool from_gui) {
		auto n = recv (fd, this, sizeof *this, MSG_DONTWAIT | MSG_TRUNC);
		if (n < 0 && (errno == EAGAIN || errno == EINTR)) return 0;
		if (n != sizeof *this || op > Op::closed || (op != Op::update && mask) || (mask >> end)) return -1;
		for (unsigned port = 0; port < end; ++port)
			if ((mask & (1u << port)) && !valid (port, value[port], from_gui)) return -1;
		return 1;
	}
};
} // namespace calf_ui
