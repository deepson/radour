// SPDX-License-Identifier: GPL-3.0-or-later
#include "lab_follow.h"
#include <cassert>
#include <random>

static void rolling ()
{
	LabFollow f;
	assert (f.origin (0, 1000, 799, 1, 0) == 0);
	assert (f.origin (0, 1000, 800, 1, 0) == 0);
	assert (f.origin (0, 1000, 820, 1, 160000) == 310);
	assert (f.origin (310, 1000, 840, 1, 320000) == 640);
	assert (f.origin (640, 1000, 840, -1, 360000) == 640);
	assert (f.origin (640, 1000, 820, -1, 520000) == 330);
	assert (f.origin (330, 1000, 800, -1, 680000) == 0);
	assert (f.origin (0, 1000, 15, -1, 800000) == 0);
	assert (f.origin (0, 1000, 900, 1, 940000) == 0);
	assert (f.origin (800, 1000, 910, 1, 990000) == 800);
	assert (f.origin (0, 1000, 900, 1, 1000000) == 0);
	assert (f.origin (0, 2000, 920, 1, 1200000) == 0);
	assert (f.origin (0, 1000, 45000, 1, 1300000) == 44800);
	for (int step : {1, 5, 120, 500, 3000}) {
		for (int dir : {1, -1}) {
			long left = dir == 1 ? 0 : 3000000;
			for (int i = 0; i < 1000; ++i) {
				const long pos = dir == 1 ? step*i : 3000999-step*i;
				long next = f.origin (left, 1000, pos, dir, i*40000);
				assert (next <= pos && next + 1000 > pos && next >= 0);
				assert (dir*(next-left) >= 0);
				left = next;
			}
		}
	}
}

static void navigation ()
{
	LabFollow f;
	// Paused cue selection: transport can stay at an unrelated position.
	f.seek (0, 1000, 4500, 0);
	assert (f.seeking ());
	assert (f.origin (0, 1000, 10, 0, 0) == 0);
	assert (f.origin (0, 1000, 10, 0, 60000) == 625);
	f.seek (625, 1000, 4500, 70000); // Located must not restart the clock
	assert (f.origin (625, 1000, 4500, 0, 120000) == 2000);
	assert (f.origin (1999, 1000, 4500, 0, 180000) == 3375); // pixel round trip
	assert (f.origin (3375, 1000, 4500, 0, 240000) == 4000);
	assert (!f.seeking ());

	// New destination wins, even before a queued frame has been painted.
	f.seek (4000, 1000, 8500, 300000);
	assert (f.origin (4000, 1000, 8500, 1, 420000) == 6000);
	f.seek (4000, 1000, 0, 430000);
	assert (f.origin (4000, 1000, 0, 0, 550000) == 2000);
	f.seek (2000, 1000, 2100, 560000);
	assert (!f.seeking ());
	assert (f.origin (2000, 1000, 2100, 0, 800000) == 2000);

	// Left edge inclusive, right edge exclusive. Dropped ticks do not
	// accumulate delay. Autoplay does not restart the animation.
	f.seek (2000, 1000, 2000, 900000);
	assert (!f.seeking ());
	f.seek (2000, 1000, 3000, 910000);
	assert (f.origin (2000, 1000, 3100, 1, 1030000) == 2250);
	assert (f.origin (2250, 1000, 3200, 1, 1910000) == 2500);
	assert (!f.seeking ());
}

static void interruption ()
{
	LabFollow f;
	for (int sign : {0, 1, -1}) {
		f.seek (0, 1000, 4500, 0);
		assert (f.origin (0, 1000, 4500, sign, 120000) == 2000);
		f.interrupt (125000);
		f.interrupt (250000); // repeated scroll extends the pause
		assert (!f.seeking ());
		assert (f.origin (500, 2000, 4500, sign, 1449999) == 500);
		assert (f.origin (500, 2000, 4500, sign, 1450000) == 500);
		assert (f.origin (500, 2000, 4500, sign, 1570000) == (sign ? 2000 : 500));
		assert (f.origin (sign ? 2000 : 500, 2000, 4500, sign, 1690000) == (sign ? 3500 : 500));
	}
	f.interrupt (2000000);
	f.seek (0, 1000, 4500, 2000001); // explicit seek supersedes hold
	assert (f.origin (0, 1000, 4500, 0, 2120001) == 2000);
	f.cancel (); // drag, preference change or session teardown
	assert (f.origin (2000, 1000, 4500, 0, 2240001) == 2000);
	f.seek (2000, 1000, 4500, 2300000);
	assert (f.origin (2000, 500, 4500, 0, 2420000) == 2000);
	assert (!f.seeking ());
	f.seek (2000, 1000, 4500, 2500000);
	assert (f.origin (1950, 1000, 4500, 0, 2620000) == 1950);
	assert (!f.seeking ());
	f.seek (0, 1000, 4500, 3000000);
	assert (f.origin (0, 1000, 4500, 0, 2900000) == 0);
	assert (!f.seeking ());
}

static void boundaries ()
{
	LabFollow f;
	for (int width : {-1, 0, 1}) {
		f.seek (0, width, 400, 0);
		assert (!f.seeking ());
		assert (f.origin (0, width, 400, 1, 1000) == 0);
	}
	f.seek (0, 1000, -1, 0);
	assert (!f.seeking ());
	f.seek (3000, 1000, 50, 0);
	assert (f.origin (3000, 1000, 50, 0, 240000, 500) == 0);
	f.seek (0, 1000, 5000, 0);
	assert (f.origin (0, 1000, 5000, 0, 240000, 5000) == 4100);
	assert (f.origin (4100, 1000, 5000, 1, 280000, 5000) == 4100);
	f.seek (4100, 1000, 8500, 300000); // pre-existing end is not a hard limit
	assert (f.origin (4100, 1000, 8500, 0, 540000, 5000) == 8000);

	// Moving the end marker while turning must not pull the view backwards.
	assert (f.origin (0, 1000, 800, 1, 600000, 5000) == 0);
	assert (f.origin (0, 1000, 820, 1, 760000, 5000) == 310);
	assert (f.origin (310, 1000, 830, 1, 800000, 900) == 310);
	assert (f.origin (310, 1000, 840, 1, 920000, 900) == 310);

	// Very short through very long pages, non-divisible widths, large
	// positions, irregular timer intervals, reverse and forward jumps.
	for (int width : {2, 3, 5, 101, 1000, 169050, 2000000000}) {
		for (LabFollow::Position dest : {0LL, 50LL, 999LL, 480000LL, 2147483648LL, 9000000000000LL}) {
			for (LabFollow::Position start : {0LL, 480000LL, 4500000000000LL}) {
				f.seek (start, width, dest, 0);
				auto left = start;
				for (int us : {0, 13000, 64000, 100000, 175000, 239999, 240000}) {
					auto next = f.origin (left, width, dest, 0, us, 480000);
					assert (next >= 0);
					assert (dest < start ? next <= left : next >= left);
					left = next;
				}
				assert (!f.seeking ());
				assert (left <= dest && dest - left < width);
			}
		}
	}
}

static void irregular_ticks ()
{
	using P = LabFollow::Position;
	std::mt19937_64 rnd (0x626851d);
	for (int j = 0; j < 2000; ++j) {
		LabFollow f;
		const P width = 2 + rnd () % 50000;
		const P end = 1 + rnd () % 2000000;
		const int dir = j % 2 ? 1 : -1;
		P cursor = rnd () % end;
		P left = cursor - std::min (cursor, P (rnd () % width));
		P now = 0;
		for (int i = 0; i < 80; ++i) {
			const P next = f.origin (left, width, cursor, dir, now, end);
			assert (next >= 0 && next <= cursor && cursor - next < width);
			assert ((next - left) * dir >= 0);
			left = next;
			cursor = std::max<P> (0, cursor + dir * P (rnd () % (width + 1)));
			now += rnd () % 110000;
		}
	}
}

static void lead_in ()
{
	for (int width = 2; width <= 64; ++width) {
		for (int gap = 1; gap < width; ++gap) {
			LabFollow f;
			const int line = 100 + width;
			const int locate = line - gap;
			f.seek_cue (100, width, locate, line, 500);
			f.seek (100, width, locate, 1000);
			assert (f.seeking ());
			auto const left = f.origin (100, width, locate, 0, 240500);
			assert (left <= locate && line - left < width);
			f.seek_cue (left, width, locate, line, 250000);
			assert (!f.seeking ());
		}
	}
	LabFollow f;
	f.seek_cue (0, 10, 9, 11, 0);
	f.seek (0, 10, 9, 1000);
	assert (f.origin (0, 10, 9, 0, 240000) == 5);
	f.seek_cue (5, 10, 13, 30, 250000);
	f.seek_cue (5, 10, 6, 8, 260000);
	assert (!f.seeking ());
}

int main ()
{
	lead_in ();
	rolling ();
	navigation ();
	interruption ();
	boundaries ();
	irregular_ticks ();
}
