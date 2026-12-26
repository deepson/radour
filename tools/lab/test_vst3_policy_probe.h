// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once

// Test-only, synchronous write_one_track() on the calling thread. The driver
// lends the probe a fixed buffer. The DSP callback never logs or allocates.
struct BlockTrace {
	struct Point {
		int offset;
		float value;
	};
	struct Block {
		int frames, count;
		float initial;
		Point points[64];
	};
	bool interpolate, gui_edit, edit_sent;
	unsigned used;
	Block blocks[4];
};
using CaptureBlocks = void (*) (BlockTrace*);
