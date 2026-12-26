// SPDX-License-Identifier: GPL-3.0-or-later
#include "../../../libs/backends/jack/jack_cycle_clock.h"
#include <cassert>
#include <cstdio>

int main ()
{
	ARDOUR::JackCycleClock clock;
	assert (!clock.missed (0xfffffc00u, 1024, 0, false));
	assert (!clock.missed (0, 1024, 0, false)); // wrap
	assert (clock.missed (2048, 1024, 0, false));
	assert (!clock.missed (3072, 1024, 0, false));
	assert (!clock.missed (5120, 1024, 1, false)); // already reported by JACK
	assert (!clock.missed (7000, 128, 1, false)); // quantum changed
	assert (!clock.missed (0, 128, 1, true));
	assert (!clock.missed (0, 128, 1, true));
	assert (!clock.missed (4096, 128, 1, false));
	assert (!clock.missed (0, 0, 1, false));
	assert (!clock.missed (0, 128, 1, false));
	assert (clock.missed (0, 128, 1, false)); // repeated block
	assert (!clock.missed (128, 128, 1, false));
	puts ("PASS JACK cycle continuity, wrap, quantum, freewheel and xrun suppression");
}
