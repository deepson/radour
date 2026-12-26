// SPDX-License-Identifier: GPL-3.0-or-later
#include "deadline_client.h"
#include <cstring>

namespace LabDeadline {
using namespace LabVst;

static void
copy_events (Bank& dst, Bank const& src) noexcept
{
	dst.clear ();
	dst.count = src.count;
	dst.used = src.used;
	std::memcpy (dst.notes, src.notes, sizeof (Note) * src.count);
	for (unsigned j = 0; j < src.used; ++j) {
		auto& to = dst.params[j];
		auto& from = src.params[j];
		to.id = from.id;
		to.count = from.count;
		std::memcpy (to.offsets, from.offsets, from.count * sizeof (uint16_t));
		std::memcpy (to.values, from.values, from.count * sizeof (double));
	}
}

Group::Group (Port const* config, unsigned count, unsigned n) noexcept : frames (n)
{
	if (!config || count > max_hosts || !n || n > LabIPC::max_frames) return;
	for (unsigned j = 0; j < count; ++j) {
		if (!config[j].sender) return;
		for (unsigned k = 0; k < j; ++k) if (ports[k].sender == config[j].sender) return;
		ports[j] = config[j];
	}
	hosts = count;
}

void
Group::Held::observe (Bank const& b) noexcept
{
	for (unsigned i = 0; i < b.count; ++i) {
		auto const& e = b.notes[i];
		if (e.kind == Kind::CC) continue;
		if (e.kind == Kind::On) {
			if (used < 16) notes[used++] = e;
			continue;
		}
		for (unsigned j = 0; j < used; ++j) {
			auto& n = notes[j];
			if (n.channel == e.channel && n.key == e.key && (e.id == -1 || n.id == e.id)) {
				notes[j] = notes[--used];
				break;
			}
		}
	}
}

void
Group::Held::release (Bank& panic) noexcept
{
	// Sender supplies channel-wide sustain off, all notes off and all sound
	// off. The remaining 16 entries carry explicit note IDs as well.
	static_assert (48 + 16 <= events);
	for (unsigned i = 0; i < used; ++i) {
		auto& n = notes[i];
		panic.note (1, {n.id, 0.f, 0, n.channel, n.key, Kind::Off});
	}
	used = 0;
}

void
Group::safety (unsigned lane, Rendered& out) noexcept
{
	if (!ports[lane].sender->take_panic (out.release)) return;
	// Avoid repeating the channel-wide reset throughout a sustained loss.
	if (released) out.release.clear ();
	else held[lane].release (out.release);
}

void
Group::fence () noexcept
{
	for (unsigned j = 0; j < hosts; ++j) ports[j].sender->seek ();
	++generation;
}

void
Group::seek () noexcept
{
	fence ();
	active = timed = false;
}

bool
Group::valid (Transport t, Payload const* src) const noexcept
{
	if (!hosts || !src || !t.valid (frames)) return false;
	for (unsigned j = 0; j < hosts; ++j) {
		auto& b = src[j].audio;
		if (b.channels != 2 || b.frames != frames || b.count) return false;
	}
	return true;
}

bool
Group::jump (Transport t) const noexcept
{
	return timed && (running != t.playing || t.sample != expected);
}

void
Group::silence (LabIPC::Block& b) const noexcept
{
	b.frames = frames;
	b.channels = 2;
	b.count = 0;
	for (unsigned c = 0; c < 2; ++c) std::memset (b.audio[c], 0, frames * sizeof (float));
}

bool
Group::begin (Transport t, Payload const* src, bool bypass) noexcept
{
	if (active || !valid (t, src)) return false;
	if (jump (t)) seek ();
	timed = active = true;
	running = t.playing;
	start = t.sample;
	expected = start + (running ? frames : 0);
	++sequence;
	for (unsigned j = 0; j < hosts; ++j) {
		if (!ports[j].instrument) LabIPC::copy_block (dry[j], src[j].audio);
	}
	prepared = bypass ? Outcome::Bypass : Outcome::Wet;
	if (bypass) return true;
	for (unsigned j = 0; j < hosts; ++j) {
		if (!src[j].events.valid (frames, true)) {
			prepared = Outcome::Rejected;
			break;
		}
		auto& sender = *ports[j].sender;
		Input input;
		if (sender.reserve (sequence, t, frames, input) != Status::Ok) {
			prepared = Outcome::Unavailable;
			break;
		}
		LabIPC::copy_block (*input.audio, src[j].audio);
		copy_events (*input.bank, src[j].events);
		if (sender.commit (sequence) != Status::Ok) {
			prepared = Outcome::Rejected;
			break;
		}
	}
	return true;
}

Result
Group::collect (Rendered* dst, unsigned budget) noexcept
{
	if (!active || !dst) return {Outcome::Invalid, 0, 0, generation, 0};
	if (budget > max_polls) budget = max_polls;
	Result result {prepared, 0, sequence, generation, start};
	Output replies[max_hosts];
	if (prepared == Outcome::Wet) {
		// Freeze the decision at the last probe. A reply arriving later
		// cannot turn a missed deadline into a partial success.
		unsigned missing = (1u << hosts) - 1;
		while (missing && result.probes < budget) {
			for (unsigned j = 0; j < hosts && result.probes < budget; ++j) {
				if (!(missing & (1u << j))) continue;
				++result.probes;
				if (ports[j].sender->ready ()) missing &= ~(1u << j);
			}
		}
		if (missing) {
			result.outcome = Outcome::Deadline;
		} else {
			for (unsigned j = 0; j < hosts; ++j) {
				if (ports[j].sender->finish (sequence, replies[j]) != Status::Ok) {
					result.outcome = Outcome::Rejected;
					break;
				}
			}
		}
	}
	active = false;
	bool const wet = result.outcome == Outcome::Wet;
	if (!wet) fence ();
	for (unsigned j = 0; j < hosts; ++j) {
		auto& out = dst[j];
		safety (j, out);
		if (wet) {
			LabIPC::copy_block (out.data.audio, *replies[j].audio);
			copy_events (out.data.events, *replies[j].bank);
			held[j].observe (out.data.events);
		} else {
			out.data.events.clear ();
			if (ports[j].instrument) silence (out.data.audio);
			else LabIPC::copy_block (out.data.audio, dry[j]);
		}
	}
	released = !wet;
	return result;
}

Result
Group::tick (Mode mode, Transport t, Payload const* src, bool bypass, Rendered* dst, unsigned budget) noexcept
{
	if (!dst || !valid (t, src) || (mode == Mode::Immediate && active)) {
		return {Outcome::Invalid, 0, 0, generation, 0};
	}
	if (jump (t)) seek (); // before emitting the previous position
	if (mode == Mode::Immediate) {
		begin (t, src, bypass);
		return collect (dst, budget);
	}
	Result due {Outcome::Priming, 0, 0, generation, 0};
	if (active) {
		due = collect (dst, hosts); // exactly one pass, never spin
	} else {
		for (unsigned j = 0; j < hosts; ++j) {
			silence (dst[j].data.audio);
			dst[j].data.events.clear ();
			safety (j, dst[j]);
		}
	}
	begin (t, src, bypass);
	return due;
}
} // namespace LabDeadline
