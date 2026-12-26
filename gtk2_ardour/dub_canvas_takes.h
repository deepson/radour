/* SPDX-License-Identifier: GPL-3.0-or-later */
#pragma once

#include <algorithm>
#include <cstddef>
#include <cstdint>
#include <utility>
#include <vector>

namespace Dubbing {

/* Absolute sample bounds, end exclusive. Count regions on all layers,
 * including muted takes. There is no approval or audibility test here. */
class TakeIndex
{
public:
	using Range = std::pair<int64_t, int64_t>;

	TakeIndex () = default;

	explicit TakeIndex (const std::vector<Range>& regions)
	{
		_starts.reserve (regions.size ());
		_ends.reserve (regions.size ());
		for (auto const& r : regions) {
			if (r.first < r.second) {
				_starts.push_back (r.first);
				_ends.push_back (r.second);
			}
		}
		std::sort (_starts.begin (), _starts.end ());
		std::sort (_ends.begin (), _ends.end ());
	}

	/* Every region already finished at 'from' also started before 'to'.
	 * Two ranks suffice even if every region overlaps every cue. */
	size_t count (double from, double to) const
	{
		if (to <= from) {
			return 0;
		}
		auto started = std::lower_bound (_starts.begin (), _starts.end (), to) - _starts.begin ();
		auto ended   = std::upper_bound (_ends.begin (), _ends.end (), from) - _ends.begin ();
		return started - ended;
	}

private:
	std::vector<int64_t> _starts;
	std::vector<int64_t> _ends;
};

} // namespace Dubbing
