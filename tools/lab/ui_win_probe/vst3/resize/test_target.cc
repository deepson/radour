// SPDX-License-Identifier: GPL-2.0-or-later
#include "vst3_resize_target.h"
#include <cassert>
#include <climits>

int main ()
{
	using DAWLab::vst3_resize_target;
	int t = 0;
	assert (vst3_resize_target (540, 383, 383, t) && t == 540);
	assert (vst3_resize_target (324, 216, 250, t) && t == 358);
	assert (vst3_resize_target (216, 324, 358, t) && t == 250);
	assert (vst3_resize_target (648, 432, 500, t) && t == 716);
	assert (vst3_resize_target (100, 100, 108, t) && t == 108);
	assert (vst3_resize_target (32733, 216, 250, t) && t == 32767);
	assert (!vst3_resize_target (32734, 216, 250, t));
	assert (!vst3_resize_target (INT_MAX, 216, 250, t));
	assert (!vst3_resize_target (0, 216, 250, t));
	assert (!vst3_resize_target (-1, 216, 250, t));
	assert (!vst3_resize_target (100, 0, 250, t));
	assert (!vst3_resize_target (100, 250, 216, t));
	assert (!vst3_resize_target (100, 1, INT_MAX, t));
}
