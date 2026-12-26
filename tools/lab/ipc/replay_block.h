// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once
#include "vst_checkpoint.h"

namespace LabRecovery {
using namespace LabCheckpoint;

// One retained input after an acknowledged snapshot. The second processor
// overwrites the active main bus, so never recover from that slot.
// Only the test supervisor can replay. This has no queue of external outputs.
class ReplayBlock {
	Boundary base {};
	uint64_t original = 0;
	uint32_t expected_crc = 0;
	Transport clock {};
	unsigned n = 0;
	alignas (64) float main[2][max_frames], key[2][max_frames];
	Bank bank {};
	Metadata metadata {};

	static void transfer (float (&to)[max_frames], const float (&from)[max_frames], unsigned frames) noexcept
	{
		std::memcpy (to, from, frames * sizeof (float));
	}

public:
	bool publish (Client& c, Snapshot const& confirmed, uint64_t ticket, Transport t, Grant const& g) noexcept
	{
		// The supervisor has already validated this private snapshot.
		auto at = confirmed.at;
		if (!g.input.audio || !g.input.bank || !g.extra || g.extra->ticket != ticket) return false;
		auto& b = *g.input.audio;
		if (original || !at.serial || !ticket || ticket != at.ticket + 1 || t.sample < 0 ||
		    uint64_t (t.sample) != at.next_sample || !t.valid (b.frames) || !t.playing || t.rate != 48000 ||
		    b.channels != 2 || !g.input.bank->valid (b.frames, true)) return false;
		base = at;
		expected_crc = confirmed.crc;
		clock = t;
		n = b.frames;
		bank = *g.input.bank;
		metadata = g.extra->source;
		for (unsigned ch = 0; ch < 2; ++ch) {
			transfer (main[ch], b.audio[ch], n);
			transfer (key[ch], g.extra->key[ch], n);
		}
		if (c.commit (ticket) != Status::Ok) return false;
		original = ticket;
		return true;
	}

	bool resubmit (Client& c, Snapshot const& restored, uint64_t ticket) noexcept
	{
		if (!original || ticket <= original || restored.crc != expected_crc || !restored.valid (base)) return false;
		Grant g;
		if (c.reserve (ticket, clock, n, g) != Status::Ok) return false;
		*g.input.bank = bank;
		g.extra->source = metadata;
		for (unsigned ch = 0; ch < 2; ++ch) {
			transfer (g.input.audio->audio[ch], main[ch], n);
			transfer (g.extra->key[ch], key[ch], n);
		}
		if (c.commit (ticket) != Status::Ok) return false;
		original = 0; // the new job is private and can be dispatched only once
		return true;
	}
};
static_assert (sizeof (ReplayBlock) <= 24 * 1024);
} // namespace LabRecovery
