// SPDX-License-Identifier: GPL-3.0-or-later
#include "ring.h"
#include <cstring>

namespace LabIPC {

bool
valid (Block const& b) noexcept
{
	if (!b.channels || b.channels > max_channels || !b.frames || b.frames > max_frames || b.count > max_events) {
		return false;
	}
	for (unsigned i = 0; i < b.count; ++i) {
		auto const& e = b.events[i];
		if (e.offset >= b.frames || (i && e.offset < b.events[i - 1].offset) || e.size > 3) {
			return false;
		}
		if (!e.size) {
			uint32_t bits;
			std::memcpy (&bits, &e.value, sizeof bits);
			if ((bits & 0x7f800000u) == 0x7f800000u) {
				return false;
			}
		}
	}
	return true;
}

void
copy_block (Block& dst, Block const& src) noexcept
{
	dst.channels = src.channels;
	dst.frames = src.frames;
	dst.count = src.count;
	std::memcpy (dst.events, src.events, src.count * sizeof (Event));
	for (unsigned c = 0; c < src.channels; ++c) {
		std::memcpy (dst.audio[c], src.audio[c], src.frames * sizeof (float));
	}
}

Push
Client::push (Block const& in) noexcept
{
	if (!valid (in)) {
		return Push::Invalid;
	}
	if (count == capacity) {
		return Push::NoSpace;
	}
	auto& p = queue[(first + count++) % capacity];
	copy_block (p.dry, in);
	// A slot is reusable only after DSP release AND local retirement.
	// At most capacity-1 local blocks remain, so none can reference next's
	// slot from the preceding lap. A missed deadline alone never frees it.
	p.sent = next - mem.done.load (std::memory_order_acquire) < capacity;
	if (!p.sent) {
		return Push::DryOnly;
	}
	auto& s = mem.slots[next % capacity];
	p.sequence = s.sequence = next;
	s.generation = epoch;
	s.success = false;
	copy_block (s.block, in);
	mem.sent.store (++next, std::memory_order_release);
	return Push::Sent;
}

bool
Client::ready () const noexcept
{
	if (!count) {
		return false;
	}
	auto const& p = queue[first];
	// Unsigned modular distance. Even across wrap, done is at most
	// capacity steps ahead of the oldest unretired sequence.
	return !p.sent || mem.done.load (std::memory_order_acquire) - (p.sequence + 1) < capacity;
}

Pop
Client::pop (Block& out) noexcept
{
	if (!count) {
		return Pop::Empty;
	}
	auto const& p = queue[first];
	Pop status = p.sent ? Pop::Late : Pop::Full;
	Block const* source = &p.dry;
	if (p.sent && ready ()) {
		auto const& s = mem.slots[p.sequence % capacity];
		if (s.success && s.sequence == p.sequence && s.generation == epoch &&
		    s.block.frames == p.dry.frames && s.block.channels == p.dry.channels && valid (s.block)) {
			status = Pop::Wet;
			source = &s.block;
		} else {
			status = Pop::Rejected;
		}
	}
	copy_block (out, *source);
	if (p.sent) {
		mem.retired.store (p.sequence + 1, std::memory_order_release);
	}
	first = (first + 1) % capacity;
	--count;
	return status;
}

void
Client::reset () noexcept
{
	first = count = 0;
	// Never rewind sent/done or clear storage possibly owned by the worker.
	mem.retired.store (next, std::memory_order_release);
	mem.generation.store (++epoch, std::memory_order_release);
}

bool
Worker::step (Process process, void* context) noexcept
{
	if (mem.sent.load (std::memory_order_acquire) == next) {
		return false;
	}
	auto& s = mem.slots[next % capacity];
	uint64_t const epoch = mem.generation.load (std::memory_order_acquire);
	// Skip queued jobs already bypassed by the host. A callback that has
	// already started cannot be revoked, but its result will never be read.
	bool const expired = mem.retired.load (std::memory_order_acquire) - (next + 1) < capacity;
	s.success = !expired && s.sequence == next && s.generation == epoch && valid (s.block) &&
	            process && process (s.block, epoch, context);
	mem.done.store (++next, std::memory_order_release);
	return true;
}

} // namespace LabIPC
