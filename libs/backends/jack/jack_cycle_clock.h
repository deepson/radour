// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once

#include <cstdint>

namespace ARDOUR {

/* JACK's wait API may resume after a skipped period without delivering
 * an xrun callback. jack_last_frame_time() is the start of this cycle,
 * independent of the transport position or the wall clock. */
class JackCycleClock
{
public:
	bool missed (uint32_t frame, uint32_t frames, uint32_t epoch, bool freewheel)
	{
		// Unsigned arithmetic intentionally follows the 32-bit JACK clock.
		bool const gap = !freewheel && frames && frames == _frames && epoch == _epoch
		                 && frame != _next;
		_next   = frame + frames;
		_frames = freewheel ? 0 : frames;
		_epoch  = epoch;
		return gap;
	}

private:
	uint32_t _next   = 0;
	uint32_t _frames = 0;
	uint32_t _epoch  = 0;
};

} // namespace ARDOUR
