// SPDX-License-Identifier: GPL-2.0-or-later
#pragma once

#include <algorithm>
#include <iterator>
#include <map>
#include <vector>

#include "temporal/range.h"

namespace ARDOUR {

/* Per-read mask of opaque bodies in the upper layers. This is local to
 * AudioPlaylist::read on the disk reader. The range endpoints are Ardour
 * time positions (including the superclock increment at the fade boundary),
 * never rounded to samples along the way.
 *
 * The old RangeList::coalesce compared every covered pair after each add,
 * including disjoint clips on the same lane. Keep a sorted, disjoint union
 * so the common append/query for the next clip is logarithmic. */
class AudioReadCoverage {
public:
	using Position = Temporal::timepos_t;
	using Range = Temporal::Range;

	void add (Range const& r)
	{
		Position lo = r.start ();
		Position hi = r.end ();
		if (hi <= lo) {
			return;
		}
		auto it = covered.lower_bound (lo);
		if (it != covered.begin () && std::prev (it)->second >= lo) {
			--it;
		}
		while (it != covered.end () && it->first <= hi) {
			lo = std::min (lo, it->first);
			hi = std::max (hi, it->second);
			it = covered.erase (it);
		}
		covered.emplace_hint (it, lo, hi);
	}

	/* Materialise just the uncovered pieces for this region, in native
	 * ascending order. The caller can then mark bodies without iterating
	 * a container while modifying it. */
	void subtract (Range const& r, std::vector<Range>& output) const
	{
		output.clear ();
		Position lo = r.start ();
		Position const hi = r.end ();
		auto it = covered.upper_bound (lo);
		if (it != covered.begin ()) {
			lo = std::max (lo, std::prev (it)->second);
		}
		for (; it != covered.end () && it->first < hi; ++it) {
			if (lo < it->first) {
				output.emplace_back (lo, it->first);
			}
			lo = it->second;
		}
		if (lo < hi) {
			output.emplace_back (lo, hi);
		}
	}
private:
	std::map<Position, Position> covered;
};
} // namespace ARDOUR
