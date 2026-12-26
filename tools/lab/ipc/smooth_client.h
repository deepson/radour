// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once

#include "ring.h"

namespace LabIPC {

// Single owner and an idle, exclusive Client. Never configure concurrently
// with tick or export. Reconfigure at a transport/graph discontinuity.
class SmoothClient {
public:
	enum class Path { Live, Smooth, Offline };
	struct Timing {
		Path path;
		unsigned frames;
		uint64_t generation;
		unsigned blocks () const noexcept { return path == Path::Offline ? 0 : path == Path::Live ? 1 : 2; }
		unsigned latency () const noexcept { return blocks () * frames; }
	};

	static constexpr unsigned fade = 32;
	SmoothClient (Client& c, unsigned frames, Path p = Path::Live) noexcept
		: client (&c), epoch (c.generation ()), quantum (frames), path (p) {}
	SmoothClient (SmoothClient const&) = delete;
	SmoothClient& operator= (SmoothClient const&) = delete;

	Timing timing () const noexcept { return {path, quantum, epoch}; }
	unsigned latency () const noexcept { return timing ().latency (); }
	bool configure (Path, unsigned frames) noexcept;
	void reset () noexcept;
	// At a block boundary after host loss, before destroying the old Client.
	// Replacement must be idle and preconfigured with the same DSP graph.
	bool replace_live (Client& replacement) noexcept;

	// Non-overlapping input/output. Drain with timing().blocks() null ticks.
	// Empty outputs latency padding. Pop describes the emitted block's DSP
	// result even if manual bypass overrides it. Never accepts Offline.
	struct Result {
		bool accepted;
		Pop status;
	};
	Result tick (Block const* input, bool bypass, Block& output) noexcept;

	// Offline only. Caller controls timeout/cancellation outside audio. No
	// output is published until Complete. Failed latches until reset or a
	// path change. A short last input is allowed. No zero padding or drain.
	enum class Export { Pending, Complete, Failed };
	bool submit (Block const& input) noexcept;
	Export collect (Block& output) noexcept;
	void cancel () noexcept;

private:
	struct Packet {
		Block dry, reply;
		bool bypass = false;
		Pop status = Pop::Empty;
		bool wet () const noexcept { return status == Pop::Wet && !bypass; }
	};
	Pop receive (Block& output) noexcept;
	Client* client;
	uint64_t epoch; // stream generation, monotonic even across new mappings
	Pop handoff = Pop::Empty;
	unsigned quantum;
	Path path;
	bool failed = false;
	Packet slots[2] {};
	unsigned next = 0;
	bool after_dry = false;
};

} // namespace LabIPC
