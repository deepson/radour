// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once

#include <atomic>
#include <cstdint>
#include <limits>
#include <type_traits>

// Linux, same executable/ABI on both sides, coherent MAP_SHARED memory.
// Exactly one Client and one Worker, each confined to its own thread.
namespace LabIPC {

constexpr unsigned capacity = 8;
constexpr unsigned max_channels = 6;
constexpr unsigned max_frames = 1024;
constexpr unsigned max_events = 64;
constexpr unsigned alignment = 64;

struct Event {
	uint32_t offset;   // zero-based sample within this block
	uint32_t id;       // parameter id or MIDI port
	float value;       // absolute parameter value
	uint8_t midi[3];
	uint8_t size;      // 0 = parameter, 1..3 = short MIDI message
};

struct alignas (alignment) Block {
	uint32_t channels, frames, count;
	Event events[max_events]; // sorted, same offset preserves order
	alignas (alignment) float audio[max_channels][max_frames];
};

static_assert (std::atomic<uint64_t>::is_always_lock_free);
static_assert (sizeof (float) == 4 && std::numeric_limits<float>::is_iec559);
static_assert (sizeof (Event) == 16 && std::is_trivially_copyable_v<Block>);
static_assert ((capacity & (capacity - 1)) == 0 && sizeof (Block::audio[0]) % alignment == 0);

bool valid (Block const&) noexcept;
// Both arguments must be disjoint, source valid. Inactive tails are unspecified.
void copy_block (Block& dst, Block const& src) noexcept;

struct alignas (alignment) Slot {
	uint64_t sequence, generation;
	bool success;
	Block block;
};

struct Shared {
	explicit Shared (uint64_t first = 0) : sent (first), retired (first), done (first) {}
	alignas (alignment) std::atomic<uint64_t> sent;
	std::atomic<uint64_t> retired; // client no longer accepts earlier results
	alignas (alignment) std::atomic<uint64_t> done;
	alignas (alignment) std::atomic<uint64_t> generation {1};
	Slot slots[capacity];
};

enum class Push { Sent, DryOnly, Invalid, NoSpace };
enum class Pop { Wet, Late, Full, Rejected, Empty };

class Client {
public:
	// Construct (and touch the dry storage) outside realtime, before first use.
	explicit Client (Shared& m) : mem (m), next (m.sent.load ()), epoch (m.generation.load ()) {}
	Client (Client const&) = delete;
	Client& operator= (Client const&) = delete;

	// Sent and DryOnly each require exactly one pop, in order, unless reset.
	// NoSpace means the caller has not drained capacity local deadlines.
	Push push (Block const&) noexcept;
	bool ready () const noexcept; // optional observation, never needed in realtime
	Pop pop (Block&) noexcept;    // deadline: never waits for a reply
	void reset () noexcept;       // discard all local deadlines, invalidate old work
	unsigned pending () const noexcept { return count; }
	uint64_t generation () const noexcept { return epoch; }

private:
	struct Pending {
		Block dry;
		uint64_t sequence;
		bool sent;
	};
	Shared& mem;
	uint64_t next, epoch;
	Pending queue[capacity] {};
	unsigned first = 0, count = 0;
};

// Process in place. The callback owns the slot only for this call. Reinitialize
// any persistent DSP state on generation change. Return false to request dry.
using Process = bool (*) (Block&, uint64_t generation, void*) noexcept;

class Worker {
public:
	explicit Worker (Shared& m) : mem (m), next (m.done.load ()) {}
	Worker (Worker const&) = delete;
	Worker& operator= (Worker const&) = delete;
	bool step (Process, void*) noexcept; // false if no request available

private:
	Shared& mem;
	uint64_t next;
};

} // namespace LabIPC
