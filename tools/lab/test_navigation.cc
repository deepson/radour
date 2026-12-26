// SPDX-License-Identifier: GPL-3.0-or-later
#include <cassert>
#include "dub_navigation.h"

using namespace Dubbing;
int main ()
{
	const std::vector<Cue> rows {{100,600,"a","one"},{100,500,"b","two"},{700,1200,"a","three"},{1250,3500,"c","four"},{6900,7400,"a","five"}};
	const std::vector<size_t> all {0,1,2,3,4}, just_a {0,2,4};
	Cursor c;
	assert (c.choose (rows, all, 3, 0, 0, 0, 0) == SIZE_MAX);
	c = {1, 0, 500};
	assert (c.choose (rows, all, 3, 7900, 0, 2000, 18000) == 1);
	assert (c.choose (rows, just_a, 3, 7900, 0, 2000, 18000) == SIZE_MAX);
	assert (c.choose (rows, {}, 3, 0, 0, 0, 18000) == SIZE_MAX);
	c = {};
	assert (c.choose (rows, {}, 1, 0, 0, 2000, 0) == SIZE_MAX);
	assert (c.choose (rows, all, -1, 0, 0, 2000, 0) == SIZE_MAX);
	assert (c.choose (rows, all, 1, 0, 0, 2000, 0) == 0);
	c = {0, 0, 500};
	assert (c.choose (rows, all, 1, 0, 0, 2000, 2000) == 1);
	assert (c.choose (rows, just_a, 1, 0, 0, 2000, 2000) == 2);
	c = {1, 0, 500};
	assert (c.choose (rows, all, -1, 0, 0, 2000, 2000) == 0);
	assert (c.choose (rows, all, 1, 0, 0, 2000, 2000) == 2);
	assert (c.choose (rows, all, 2, 0, 0, 2000, 2000) == 1);
	assert (c.choose (rows, all, 2, 550, 0, 2000, 2000) == 0);
	assert (c.choose (rows, all, 2, 1210, 0, 2000, 2000) == 3);
	assert (c.choose (rows, all, 1, 5500, 0, 2000, 2000) == 4);
	assert (c.choose (rows, all, -1, 5500, 0, 2000, 2000) == 3);
	assert (c.choose (rows, all, 1, 8000, 0, 0, 2000) == SIZE_MAX);
	assert (c.choose (rows, all, -1, 8000, 0, 0, 2000) == 4);
	c = {4, 800, 1000};
	assert (c.choose (rows, all, -1, 800, 0, 1000, 1010) == 3);
	assert (c.choose (rows, all, -1, 800, 0, 1000, 2000) == 2);
	assert (c.choose (rows, all, 1, 5900, 0, 1000, 2000) == SIZE_MAX);
	c = {3, 0, 1000, true};
	assert (c.choose (rows, all, 1, 0, 0, 0, 1010) == 4);
	assert (c.choose (rows, all, 1, 0, 0, 0, 5000) == 4);
	assert (c.choose (rows, all, 1, 120, 0, 0, 5000) == 2);
	const auto x = span (rows[0], -200, 2000);
	assert (x.locate == 0 && x.start == 0 && x.end == 400);
	const auto y = span (rows[4], 510, 1000);
	assert (y.locate == 6410 && y.start == 7410 && y.end == 7910);
}
