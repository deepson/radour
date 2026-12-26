// SPDX-License-Identifier: GPL-3.0-or-later
#include "vst_ipc.h"
#include <initializer_list>
#include <cstring>

namespace LabVst {
using namespace LabIPC;

bool
Transport::valid (unsigned frames) const noexcept
{
	return frames && frames <= max_frames && sample <= INT64_MAX - frames &&
	       rate >= 8000 && rate <= 768000 && tempo > 0 && tempo <= 1000 &&
	       ppq >= -1e12 && ppq <= 1e12 && numerator && denominator &&
	       !(denominator & (denominator - 1)) && (!recording || playing);
}

static bool normalized (double v) noexcept { return v >= 0. && v <= 1.; }

bool
Queue::add (unsigned frames, int offset, double v) noexcept
{
	if (count > points || offset < 0 || unsigned (offset) >= frames || !normalized (v)) return false;
	if (count && offsets[count - 1] > offset) return false;
	if (count && offsets[count - 1] == offset) {
		values[count - 1] = v; // same parameter, same sample: last wins
		return true;
	}
	if (count == points) return false;
	offsets[count] = offset;
	values[count++] = v;
	return true;
}

int
Bank::queue (uint32_t id) noexcept
{
	if (used <= queues && id <= 0x7fffffff) {
		for (unsigned j = 0; j < used; ++j) {
			if (params[j].id == id) return j;
		}
		if (used < queues) {
			params[used].id = id;
			params[used].count = 0;
			return used++;
		}
	}
	bad = true;
	return -1;
}

static bool
valid_note (Note const& n, unsigned frames) noexcept
{
	return n.offset < frames && n.channel < 16 && n.key < 128 && n.id >= -1 &&
	       normalized (n.value) && (n.kind == Kind::On || n.kind == Kind::Off || n.kind == Kind::CC);
}

bool
Bank::note (unsigned frames, Note n) noexcept
{
	if (count >= events || !valid_note (n, frames) || (count && notes[count - 1].offset > n.offset)) {
		bad = true;
		return false;
	}
	notes[count++] = n;
	return true;
}

bool
Bank::valid (unsigned frames, bool input) const noexcept
{
	if (bad || count > events || used > queues) return false;
	for (unsigned i = 0; i < count; ++i) {
		if (!valid_note (notes[i], frames) || (input && notes[i].kind == Kind::CC) ||
		    (i && notes[i - 1].offset > notes[i].offset)) return false;
	}
	for (unsigned j = 0; j < used; ++j) {
		auto const& q = params[j];
		if (q.id > 0x7fffffff || !q.count || q.count > points) return false;
		for (unsigned k = 0; k < j; ++k) if (params[k].id == q.id) return false;
		for (unsigned i = 0; i < q.count; ++i) {
			if (!normalized (q.values[i]) || q.offsets[i] >= frames ||
			    (i && q.offsets[i - 1] >= q.offsets[i])) return false;
		}
	}
	return true;
}

static bool
write_value (Input& in, uint32_t id, int offset, double value) noexcept
{
	int index = in.bank->queue (id);
	if (index >= 0 && in.bank->params[index].add (in.audio->frames, offset, value)) return true;
	in.bank->bad = true;
	return false;
}

bool
Input::point (uint32_t id, int offset, double value) noexcept
{
	// Never silently merge independent automation with MIDI controller lanes.
	if (id >= cc_base && id < cc_base + 16 * 128) {
		bank->bad = true;
		return false;
	}
	return write_value (*this, id, offset, value);
}

bool
Input::midi (int offset, unsigned status, unsigned key, unsigned value, int32_t id) noexcept
{
	if (offset >= 0 && unsigned (offset) < audio->frames && status <= 255 && key < 128 && value < 128) {
		auto ch = uint8_t (status & 15);
		switch (status & 0xf0) {
		case 0xb0: return write_value (*this, cc_base + ch * 128 + key, offset, value / 127.);
		case 0x80:
		case 0x90:
			return bank->note (audio->frames, {id, value / 127.f, uint16_t (offset), ch, uint8_t (key),
			                                  (status & 0xf0) == 0x90 && value ? Kind::On : Kind::Off});
		}
	}
	bank->bad = true;
	return false;
}

static bool
unused (Bus const& b) noexcept
{
	return !b.ring.sent.load () && !b.ring.done.load () && !b.ring.retired.load () &&
	       b.ring.generation.load () == 1;
}

Sender::Sender (Bus& fresh) noexcept : bus (unused (fresh) ? &fresh : nullptr) {}

void
Sender::invalidate () noexcept
{
	state = State::Idle;
	panic = true;
	have_clock = false;
	if (bus) {
		bus->ring.retired.store (sequence, std::memory_order_release);
		bus->ring.generation.store (++generation, std::memory_order_release);
	}
}

void Sender::seek () noexcept { invalidate (); }
void Sender::disconnect () noexcept { invalidate (); bus = nullptr; }

bool
Sender::attach (Bus& fresh) noexcept
{
	if (bus || !unused (fresh)) return false;
	bus = &fresh;
	sequence = 0;
	invalidate ();
	return true;
}

bool
Sender::take_panic (Bank& out) noexcept
{
	out.clear ();
	if (!panic) return false;
	static_assert (events >= 16 * 3);
	for (uint8_t c = 0; c < 16; ++c) {
		for (uint8_t cc : {64, 123, 120}) {
			out.notes[out.count++] = {-1, 0.f, 0, c, cc, Kind::CC};
		}
	}
	panic = false;
	return true;
}

bool
Sender::silence_on_loss (unsigned frames, Block& audio, Bank& controls) noexcept
{
	if (!frames || frames > max_frames) return false;
	audio.frames = frames;
	audio.channels = width;
	audio.count = 0;
	for (unsigned c = 0; c < width; ++c) std::memset (audio.audio[c], 0, frames * sizeof (float));
	take_panic (controls);
	return true;
}

Status
Sender::reserve (uint64_t ticket, Transport clock, unsigned frames, Input& out, unsigned channels) noexcept
{
	out = {};
	if (ticket <= last) return Status::Stale;
	if (state != State::Idle) return Status::Busy;
	bool gap = last && ticket != last + 1;
	last = ticket; // also consume invalid, dropped and disconnected requests
	if (!bus) return Status::Disconnected;
	if (!channels || channels > max_channels || !clock.valid (frames)) {
		invalidate ();
		return Status::Invalid;
	}
	if (gap || (have_clock && (channels != width || running != clock.playing || clock.sample != expected))) invalidate ();
	if (sequence - bus->ring.done.load (std::memory_order_acquire) >= capacity) {
		invalidate ();
		return Status::Full;
	}
	have_clock = true;
	expected = clock.sample + (clock.playing ? frames : 0);
	running = clock.playing;
	auto& p = bus->packets[sequence % capacity];
	auto& b = bus->ring.slots[sequence % capacity].block;
	p.clock = clock;
	p.ticket = ticket;
	p.input.clear ();
	p.output.clear ();
	b.channels = width = channels;
	b.frames = length = frames;
	b.count = 0; // the VST banks replace legacy interleaved events
	state = State::Writing;
	out = {&b, &p.input};
	return Status::Ok;
}

Status
Sender::commit (uint64_t ticket) noexcept
{
	if (ticket != last || state != State::Writing) return Status::Stale;
	auto& s = bus->ring.slots[sequence % capacity];
	if (s.block.frames != length || s.block.channels != width || s.block.count ||
	    !bus->packets[sequence % capacity].input.valid (length, true)) {
		invalidate ();
		return Status::Invalid;
	}
	s.sequence = sequence;
	s.generation = generation;
	s.success = false;
	state = State::Sent;
	bus->ring.sent.store (++sequence, std::memory_order_release);
	return Status::Ok;
}

bool
Sender::ready () const noexcept
{
	return state == State::Sent && bus->ring.done.load (std::memory_order_acquire) == sequence;
}

Status
Sender::finish (uint64_t ticket, Output& out) noexcept
{
	out = {};
	if (ticket != last || state != State::Sent) return Status::Stale;
	if (!ready ()) {
		invalidate (); // never inspect storage still owned by the worker
		return Status::Late;
	}
	auto& s = bus->ring.slots[(sequence - 1) % capacity];
	auto& p = bus->packets[(sequence - 1) % capacity];
	if (!s.success || s.sequence != sequence - 1 || s.generation != generation || p.ticket != ticket ||
	    s.block.frames != length || s.block.channels != width || s.block.count || !p.output.valid (length, false)) {
		invalidate ();
		return Status::Rejected;
	}
	out = {&s.block, &p.output};
	bus->ring.retired.store (sequence, std::memory_order_release);
	state = State::Idle;
	return Status::Ok;
}

} // namespace LabVst
