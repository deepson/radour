// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once

#include "ring.h"

// Linux, same ABI. A slot carries no SDK objects, vtables or process pointers.
namespace LabVst {
constexpr unsigned events = 64, queues = 8, points = 32;
constexpr uint32_t cc_base = 0x60000000; // fixture's pre-negotiated CC assignment
constexpr uint32_t gain_id = 17;

struct Transport {
	int64_t sample;
	double rate, tempo, ppq;
	uint16_t numerator, denominator;
	bool playing, recording;
	bool valid (unsigned frames) const noexcept;
};

enum class Kind : uint8_t { On, Off, CC };
struct Note {
	int32_t id;
	float value;
	uint16_t offset;
	uint8_t channel, key;
	Kind kind;
};

struct Queue {
	double values[points];
	uint16_t offsets[points];
	uint32_t id, count;

	bool add (unsigned frames, int offset, double value) noexcept;
};

struct Bank {
	Note notes[events];
	Queue params[queues];
	unsigned count, used;
	bool bad;

	void clear () noexcept { count = used = 0; bad = false; }
	int queue (uint32_t id) noexcept;
	bool note (unsigned frames, Note) noexcept;
	bool valid (unsigned frames, bool input) const noexcept;
};

// Short-lived writer. All accepted events land directly in shared storage.
struct Input {
	LabIPC::Block* audio;
	Bank* bank;
	bool midi (int offset, unsigned status, unsigned key, unsigned value, int32_t note_id = -1) noexcept;
	bool point (uint32_t id, int offset, double value) noexcept;
};
struct Output {
	LabIPC::Block const* audio;
	Bank const* bank;
};

struct alignas (LabIPC::alignment) Packet {
	Transport clock;
	uint64_t ticket;
	Bank input, output;
};
static_assert (std::is_trivially_copyable_v<Packet>);

struct Bus {
	LabIPC::Shared ring {};
	Packet packets[LabIPC::capacity];
};

enum class Status { Ok, Busy, Stale, Invalid, Full, Late, Rejected, Disconnected };

// Exclusive single producer, one live deadline. More than one physical slot
// is needed because a late worker may still own previous blocks.
class Sender {
public:
	explicit Sender (Bus& fresh) noexcept;
	Sender (Sender const&) = delete;
	Sender& operator= (Sender const&) = delete;
	// Nonzero monotone tickets survive seeks and reconnects. Never assign
	// a fresh ticket to a retry. Input expires at commit or cancellation.
	// The receiver must support the requested main bus width.
	Status reserve (uint64_t ticket, Transport, unsigned frames, Input&, unsigned channels = 2) noexcept;
	Status commit (uint64_t ticket) noexcept;
	bool ready () const noexcept;
	// Output is borrowed until next reserve or discontinuity, only on Ok.
	Status finish (uint64_t ticket, Output&) noexcept;
	void disconnect () noexcept;
	bool attach (Bus& fresh) noexcept;
	void seek () noexcept;
	// Deliver this independent batch before any further downstream MIDI.
	bool take_panic (Bank&) noexcept;
	// Instrument fallback uses caller-owned, disjoint storage. Never substitute
	// this for an export or report the result as a processed block.
	bool silence_on_loss (unsigned frames, LabIPC::Block&, Bank&) noexcept;

private:
	void invalidate () noexcept;
	Bus* bus;
	enum class State { Idle, Writing, Sent } state = State::Idle;
	uint64_t last = 0, sequence = 0, generation = 1;
	unsigned length = 0, width = 2;
	bool panic = false, running = false, have_clock = false;
	int64_t expected = 0;
};

} // namespace LabVst
