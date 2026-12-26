// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once
#include <lv2/core/lv2.h>
#include <lv2/atom/atom.h>
#include <lv2/atom/util.h>
#include <lv2/urid/urid.h>
#include <sys/socket.h>
#include <poll.h>
#include <unistd.h>
#include <cstddef>
#include <cerrno>
#include <cmath>
#include <cstdlib>
#include <cstring>
#include <fstream>
#include <iostream>
#include <map>
#include <stdexcept>
#include <string>

namespace eq {
constexpr char dsp_uri[] = "http://eq10q.sourceforge.net/eq/eq10qs";
constexpr char ui_uri[] = "http://eq10q.sourceforge.net/eq/eq10q/gui";
constexpr unsigned gain = 2, notify = 61, control = 62;

inline void check (bool ok, const char* message)
{
	if (!ok) throw std::runtime_error (message);
}

inline bool mapped (const char* text)
{
	std::ifstream maps ("/proc/self/maps");
	std::string line;
	while (std::getline (maps, line)) if (line.find (text) != std::string::npos) return true;
	return false;
}

// Same bounded set of wire URIDs in both processes, independent of registration order.
struct IDs {
	std::map<std::string, LV2_URID> table;
	static LV2_URID map (void* data, const char* uri) {
		auto& t = static_cast<IDs*> (data)->table;
		if (auto it = t.find (uri); it != t.end ()) return it->second;
		return t.emplace (uri, t.size () + 1).first->second;
	}
	LV2_URID_Map mapper {this, map};
	LV2_Feature feature {LV2_URID__map, &mapper};
	const LV2_Feature* features[2] {&feature, nullptr};
	LV2_URID object = map (this, LV2_ATOM__Object);
	LV2_URID sequence = map (this, LV2_ATOM__Sequence);
	LV2_URID number = map (this, LV2_ATOM__Double);
	LV2_URID transfer = map (this, LV2_ATOM__eventTransfer);
	LV2_URID vector = map (this, LV2_ATOM__Vector);
	LV2_URID on = map (this, "http://eq10q.sourceforge.net/atom#ffton");
	LV2_URID off = map (this, "http://eq10q.sourceforge.net/atom#fftoff");
	LV2_URID spectrum = map (this, "http://eq10q.sourceforge.net/atom#fftdataevent");
	LV2_URID bins = map (this, "http://eq10q.sourceforge.net/atom#fftdatakey");
	LV2_URID request = map (this, "http://eq10q.sourceforge.net/atom#sampleraterequest");
	LV2_URID response = map (this, "http://eq10q.sourceforge.net/atom#samplerate");
	LV2_URID key = map (this, "http://eq10q.sourceforge.net/atom#sampleratekey");
};

enum class Op : uint32_t { init, value, atom, show, ready, up, down, toggle, spectrum, quit, failed, drop };

// Local SOCK_SEQPACKET, same architecture. No object pointers or shared GTK state.
struct Disconnected : std::runtime_error {
	Disconnected () : std::runtime_error ("peer disconnected") {}
};

struct Message {
	Op op;
	uint32_t port = 0;
	float value = 0, low = 0, high = 0;
	char name[64] {};
	uint32_t discrete = 0;
	uint32_t size = 0;
	alignas(8) unsigned char data[73728] {};

	bool send_to (int fd) const {
		if (size > sizeof data) return false;
		const ssize_t length = offsetof (Message, data) + size;
		return send (fd, this, length, MSG_NOSIGNAL | MSG_DONTWAIT) == length;
	}

	static Message receive (int fd, int timeout) {
		pollfd p {fd, POLLIN, 0};
		check (poll (&p, 1, timeout) == 1, "peer timed out");
		Message msg {};
		const auto count = recv (fd, &msg, sizeof msg, MSG_TRUNC);
		if (count == 0) throw Disconnected ();
		check (count == static_cast<ssize_t> (offsetof (Message, data) + msg.size), "malformed frame");
		check (msg.op <= Op::drop && msg.size <= sizeof msg.data && msg.port < 64 &&
		       std::isfinite (msg.value) && std::isfinite (msg.low) && std::isfinite (msg.high), "invalid frame");
		check ((msg.op == Op::atom || msg.op == Op::spectrum)
		           ? msg.size >= sizeof (LV2_Atom_Object)
		           : msg.size == 0, "unexpected payload");
		return msg;
	}

	const LV2_Atom_Object* as_object (const IDs& ids, LV2_URID type) const {
		check ((op == Op::atom || op == Op::spectrum) && size >= sizeof (LV2_Atom_Object) && size <= sizeof data, "bad atom size");
		auto* obj = reinterpret_cast<const LV2_Atom_Object*> (data);
		check (obj->atom.type == ids.object && obj->atom.size == size - sizeof (LV2_Atom) &&
		       obj->body.otype == type, "wrong EQ10Q object");
		return obj;
	}
};

inline void guard ()
{
	const char* marker = std::getenv ("DAWLAB_EQ_PEER_TEST");
	const char* display = std::getenv ("DISPLAY");
	check (marker && !std::strcmp (marker, "1") && display && !std::strcmp (display, ":235") &&
	       access ("/run/eq-test", F_OK) == 0, "use the isolated test runner");
}
} // namespace eq
