// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once
#include <lv2/atom/atom.h>
#include <lv2/ui/ui.h>
#include <lv2/urid/urid.h>
#include <sys/socket.h>
#include <unistd.h>
#include <cerrno>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstddef>
#include <cstring>

namespace eq_live {
constexpr char plugin[] = "http://eq10q.sourceforge.net/eq/eq10qs";
constexpr char native_ui[] = "http://eq10q.sourceforge.net/eq/eq10q/gui";
constexpr char external_ui[] = "urn:dawlab:eq10qs:external-v1";
constexpr int channel = 3;
constexpr uint32_t max_frame = 16432; // object + property + vector header + 2049 doubles

struct Port {
	unsigned index;
	const char* symbol;
	float low, high, initial;
	bool discrete;
};
#include "eq_ports.inc" // generated from the pinned stereo TTL
static_assert (sizeof ports / sizeof *ports == 54, "EQ10Q Stereo control count");

inline bool writable (unsigned i, float value)
{
	for (auto& p : ports)
		if (p.index == i) return std::isfinite (value) && value >= p.low && value <= p.high &&
		                         (!p.discrete || std::trunc (value) == value);
	return false;
}

// Include the vocabulary used by lv2_atom_forge_init as well as EQ10Q's uris.h.
// Only integer IDs cross the socket. Their values come from this host instance.
constexpr const char* uris[] = {
	LV2_ATOM__Object, LV2_ATOM__Double, LV2_ATOM__Vector, LV2_ATOM__eventTransfer,
	"http://eq10q.sourceforge.net/atom#sampleraterequest",
	"http://eq10q.sourceforge.net/atom#samplerate",
	"http://eq10q.sourceforge.net/atom#sampleratekey",
	"http://eq10q.sourceforge.net/atom#ffton",
	"http://eq10q.sourceforge.net/atom#fftoff",
	"http://eq10q.sourceforge.net/atom#fftdataevent",
	"http://eq10q.sourceforge.net/atom#fftdatakey",
	LV2_ATOM__Blank, LV2_ATOM__Bool, LV2_ATOM__Chunk, LV2_ATOM__Float, LV2_ATOM__Int,
	LV2_ATOM__Long, LV2_ATOM__Literal, LV2_ATOM__Path, LV2_ATOM__Property, LV2_ATOM__Resource,
	LV2_ATOM__Sequence, LV2_ATOM__String, LV2_ATOM__Tuple, LV2_ATOM__URI, LV2_ATOM__URID
};
enum ID { Object, Double, Vector, Transfer, Request, Rate, RateKey, On, Off, Spectrum, Bins };
struct Setup {
	uint32_t ids[sizeof uris / sizeof *uris] {};
	char title[256] {};
	static LV2_URID map (void* data, const char* uri) {
		for (unsigned i = 0; i < sizeof uris / sizeof *uris; ++i)
			if (!strcmp (uris[i], uri)) return static_cast<Setup*> (data)->ids[i];
		return 0;
	}
	bool command (const void* data, uint32_t size) const {
		if (size != sizeof (LV2_Atom_Object)) return false;
		LV2_Atom_Object obj;
		memcpy (&obj, data, size);
		return obj.atom.type == ids[Object] && obj.atom.size == sizeof obj.body &&
		       (obj.body.otype == ids[Request] || obj.body.otype == ids[On] || obj.body.otype == ids[Off]);
	}
	// The DSP emits exactly one property in each supported notification.
	bool reply (const void* data, uint32_t size) const {
		struct Body { LV2_Atom_Object obj; LV2_Atom_Property_Body property; } body;
		if (size < sizeof body || size > max_frame) return false;
		memcpy (&body, data, sizeof body);
		const auto& p = body.property;
		if (body.obj.atom.type != ids[Object] || body.obj.atom.size != size - sizeof (LV2_Atom) ||
		    p.value.size != size - sizeof body) return false;
		if (body.obj.body.otype == ids[Rate]) {
			if (p.key != ids[RateKey] || p.value.type != ids[Double] || p.value.size != sizeof (double)) return false;
			double hz;
			memcpy (&hz, static_cast<const char*> (data) + sizeof body, sizeof hz);
			return std::isfinite (hz) && hz > 0;
		}
		if (body.obj.body.otype != ids[Spectrum] || p.key != ids[Bins] || p.value.type != ids[Vector] ||
		    p.value.size != sizeof (LV2_Atom_Vector_Body) + 2049 * sizeof (double)) return false;
		LV2_Atom_Vector_Body vec;
		memcpy (&vec, static_cast<const char*> (data) + sizeof body, sizeof vec);
		return vec.child_type == ids[Double] && vec.child_size == sizeof (double);
	}
};

enum class Op : uint32_t { setup, ready, port, show, closed };
struct Header { Op op; uint32_t index, size, format; };
struct Packet {
	Header h;
	alignas(8) unsigned char data[max_frame];

	// 1 -> complete packet, 0 -> queue empty, -1 -> disconnect or invalid frame.
	int receive (int fd) {
		const auto n = recv (fd, this, sizeof *this, MSG_TRUNC | MSG_DONTWAIT);
		if (n < 0 && (errno == EAGAIN || errno == EINTR)) return 0;
		if (n < static_cast<ssize_t> (sizeof h) || h.op > Op::closed || h.size > sizeof data ||
		    n != static_cast<ssize_t> (sizeof h + h.size) ||
		    (h.op != Op::setup && h.op != Op::port && (h.size || h.index || h.format))) return -1;
		return 1;
	}
};

static_assert (offsetof (Packet, data) == sizeof (Header), "invalid wire layout");

inline bool post (int fd, Op op, uint32_t index = 0, uint32_t size = 0,
                  uint32_t format = 0, const void* data = nullptr)
{
	if (size > sizeof (Packet::data) || (size && !data)) return false;
	Header h {op, index, size, format};
	iovec parts[] = {{&h, sizeof h}, {const_cast<void*> (data), size}};
	msghdr m {};
	m.msg_iov = parts;
	m.msg_iovlen = size ? 2 : 1;
	return sendmsg (fd, &m, MSG_DONTWAIT | MSG_NOSIGNAL) == static_cast<ssize_t> (sizeof h + size);
}

inline bool tracing () { return std::getenv ("DAWLAB_EQ_TRACE") != nullptr; }
} // namespace eq_live
