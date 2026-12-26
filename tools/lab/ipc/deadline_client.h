// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once
#include "vst_ipc.h"

namespace LabDeadline {
constexpr unsigned max_hosts = 4;
constexpr unsigned max_polls = 64; // total readiness probes across the entire group

enum class Mode { Immediate, Pipeline };
enum class Outcome { Invalid, Priming, Wet, Deadline, Rejected, Unavailable, Bypass };

struct Port {
	LabVst::Sender* sender;
	bool instrument; // silence instead of dry input on loss
};
struct Payload {
	LabIPC::Block audio;
	LabVst::Bank events;
};
struct Rendered {
	Payload data;
	LabVst::Bank release; // deliver before data.events, even on a seek
};
struct Result {
	Outcome outcome;
	unsigned probes;
	uint64_t ticket, epoch;
	int64_t sample;
};

// A single-owner group of synchronous stems. No per-host poll budgets.
// Exactly one outstanding packet per host, all replies published together.
class Group {
public:
	Group (Port const*, unsigned count, unsigned frames) noexcept;
	Group (Group const&) = delete;
	Group& operator= (Group const&) = delete;

	// begin/collect can bracket independent work in the same graph cycle.
	// Use a single owner and non-overlapping arrays of count elements.
	bool begin (LabVst::Transport, Payload const*, bool bypass = false) noexcept;
	Result collect (Rendered*, unsigned budget) noexcept;
	Result tick (Mode, LabVst::Transport, Payload const*, bool bypass, Rendered*, unsigned budget = max_polls) noexcept;
	void seek () noexcept;
	unsigned latency (Mode mode) const noexcept { return mode == Mode::Pipeline ? frames : 0; }
	bool pending () const noexcept { return active; }
	uint64_t epoch () const noexcept { return generation; }

private:
	struct Held {
		LabVst::Note notes[16];
		unsigned used = 0;
		void observe (LabVst::Bank const&) noexcept;
		void release (LabVst::Bank&) noexcept;
	};
	void fence () noexcept;
	bool valid (LabVst::Transport, Payload const*) const noexcept;
	bool jump (LabVst::Transport) const noexcept;
	void silence (LabIPC::Block&) const noexcept;
	void safety (unsigned, Rendered&) noexcept;

	unsigned hosts = 0, frames;
	Port ports[max_hosts] {};
	Held held[max_hosts] {};
	LabIPC::Block dry[max_hosts] {};
	uint64_t sequence = 0, generation = 1;
	bool active = false, running = false, timed = false, released = false;
	int64_t expected = 0, start = 0;
	Outcome prepared = Outcome::Invalid;
};
} // namespace LabDeadline
