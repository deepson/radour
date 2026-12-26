// SPDX-License-Identifier: GPL-3.0-or-later
// Native LV2 boundary. No file access, locks, heap or state replacement in run().
#include <lv2/core/lv2.h>
#include <lv2/atom/util.h>
#include <lv2/midi/midi.h>
#include <lv2/state/state.h>
#include <lv2/urid/urid.h>
#include "ardour/lv2_extensions.h"
#include <algorithm>
#include <atomic>
#include <cmath>
#include <cstring>
#include <fstream>
#include <memory>
#include <vector>

extern "C" {
struct Kit;
Kit* octet_decode (const uint8_t*, size_t, double);
void octet_free (Kit*);
void octet_send (Kit*, uint8_t, uint8_t, uint8_t);
void octet_render (Kit*, float**, uint32_t, uint32_t);
}

namespace {
struct Instrument {
	double rate;
	LV2_URID midi, key, chunk;
	LV2_Atom_Sequence* events = nullptr;
	float* out[16] = {};
	std::vector<uint8_t> data;
	Kit* kit = nullptr;
	const LV2_Inline_Display* draw = nullptr;
	LV2_Inline_Display_Image_Surface image = {};
	std::atomic<unsigned> levels[8] {};
	std::vector<uint32_t> pixels;
	~Instrument () { octet_free (kit); }

	bool load (const uint8_t* bytes, size_t size) {
		std::unique_ptr<Kit, decltype (&octet_free)> next (octet_decode (bytes, size, rate), octet_free);
		if (!next) return false;
		data.assign (bytes, bytes + size);
		octet_free (kit);
		kit = next.release ();
		return true;
	}
};
static_assert (std::atomic<unsigned>::is_always_lock_free);

LV2_Handle create (const LV2_Descriptor*, double rate, const char* path, const LV2_Feature* const* features) try {
	auto p = std::make_unique<Instrument> ();
	p->rate = rate;
	LV2_URID_Map* map = nullptr;
	for (auto f = features; *f; ++f) {
		if (!strcmp ((*f)->URI, LV2_URID__map)) map = static_cast<LV2_URID_Map*> ((*f)->data);
		if (!strcmp ((*f)->URI, LV2_INLINEDISPLAY__queue_draw)) p->draw = static_cast<LV2_Inline_Display*> ((*f)->data);
	}
	if (!map) return nullptr;
	p->midi = map->map (map->handle, LV2_MIDI__MidiEvent);
	p->key = map->map (map->handle, "urn:dawlab:octet#kit");
	p->chunk = map->map (map->handle, LV2_ATOM__Chunk);
	std::ifstream file (std::string (path) + "factory.oct", std::ios::binary | std::ios::ate);
	if (!file || file.tellg () < 1 || file.tellg () > 8000000) return nullptr;
	std::vector<uint8_t> bank (file.tellg ());
	file.seekg (0);
	if (!file.read ((char*) bank.data (), bank.size ()) || !p->load (bank.data (), bank.size ())) return nullptr;
	return p.release ();
} catch (...) { return nullptr; }

void connect_port (LV2_Handle h, uint32_t port, void* data) {
	auto p = static_cast<Instrument*> (h);
	if (!port) p->events = static_cast<LV2_Atom_Sequence*> (data);
	else if (port <= 16) p->out[port-1] = static_cast<float*> (data);
}
void reset (LV2_Handle h) { octet_send (static_cast<Instrument*> (h)->kit, 0xb0, 120, 0); }
void run (LV2_Handle h, uint32_t n) {
	auto p = static_cast<Instrument*> (h);
	for (auto o : p->out) if (o) std::fill_n (o, n, 0.f);
	uint32_t start = 0;
	if (p->events) {
		LV2_ATOM_SEQUENCE_FOREACH (p->events, ev) {
			if (ev->body.type != p->midi || ev->body.size != 3 || ev->time.frames < start || ev->time.frames >= n) continue;
			auto m = reinterpret_cast<const uint8_t*> (ev + 1);
			octet_render (p->kit, p->out, start, ev->time.frames);
			octet_send (p->kit, m[0], m[1], m[2]);
			start = ev->time.frames;
		}
	}
	octet_render (p->kit, p->out, start, n);
	if (!p->draw) return;
	bool changed = false;
	for (int j = 0; j < 8; ++j) {
		float peak = 0;
		for (int i = 2*j; i <= 2*j+1; ++i) if (p->out[i])
			for (uint32_t t = 0; t < n; ++t) peak = std::max (peak, std::abs (p->out[i][t]));
		unsigned l = std::min (100.f, peak * 150.f);
		changed |= p->levels[j].exchange (l, std::memory_order_relaxed) != l;
	}
	if (changed) p->draw->queue_draw (p->draw->handle);
}
LV2_State_Status save (LV2_Handle h, LV2_State_Store_Function store, LV2_State_Handle arg, uint32_t, const LV2_Feature* const*) {
	auto p = static_cast<Instrument*> (h);
	return store (arg, p->key, p->data.data (), p->data.size (), p->chunk, LV2_STATE_IS_POD | LV2_STATE_IS_PORTABLE);
}
LV2_State_Status restore (LV2_Handle h, LV2_State_Retrieve_Function get, LV2_State_Handle arg, uint32_t, const LV2_Feature* const*) try {
	auto p = static_cast<Instrument*> (h);
	size_t size = 0;
	uint32_t type, flags;
	auto data = static_cast<const uint8_t*> (get (arg, p->key, &size, &type, &flags));
	if (!data) return LV2_STATE_SUCCESS;
	return type == p->chunk && p->load (data, size) ? LV2_STATE_SUCCESS : LV2_STATE_ERR_BAD_TYPE;
} catch (...) { return LV2_STATE_ERR_UNKNOWN; }
LV2_Inline_Display_Image_Surface* render (LV2_Handle h, uint32_t w, uint32_t height) try {
	auto p = static_cast<Instrument*> (h);
	w = std::min (w, 2048u);
	height = std::min (height, w/3);
	if (!w || !height) return nullptr;
	p->pixels.assign (w*height, 0xff14191c);
	for (unsigned j = 0; j < 8; ++j) {
		unsigned span = p->levels[j].load (std::memory_order_relaxed) * height / 100;
		for (unsigned y = height - std::max (span, 1u); y < height; ++y)
			for (unsigned x = j*w/8+1; x < (j+1)*w/8; ++x)
				p->pixels[y*w+x] = span ? 0xff74ddaa : 0xff52646c;
	}
	p->image = { reinterpret_cast<unsigned char*> (p->pixels.data ()), int (w), int (height), int (4*w) };
	return &p->image;
} catch (...) { return nullptr; }
const void* extension (const char* uri) {
	static const LV2_State_Interface state { save, restore };
	static const LV2_Inline_Display_Interface display { render };
	if (!strcmp (uri, LV2_STATE__interface)) return &state;
	if (!strcmp (uri, LV2_INLINEDISPLAY__interface)) return &display;
	return nullptr;
}
}
LV2_SYMBOL_EXPORT const LV2_Descriptor* lv2_descriptor (uint32_t i) {
	static const LV2_Descriptor d { "urn:dawlab:octet", create, connect_port, reset, run, reset,
		[] (LV2_Handle h) { delete static_cast<Instrument*> (h); }, extension };
	return i == 0 ? &d : nullptr;
}
