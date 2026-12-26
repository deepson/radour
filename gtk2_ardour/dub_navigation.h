/* SPDX-License-Identifier: GPL-3.0-or-later */
#pragma once

#include <algorithm>
#include <limits>
#include "dub_cues.h"

namespace Dubbing {

struct Span {
	int64_t start;
	int64_t end;
	int64_t locate;
};

inline Span
span (const Cue& cue, int64_t offset, int64_t preroll)
{
	const int64_t start = std::max<int64_t> (0, cue.start_ms + offset);
	return {start, std::max<int64_t> (0, cue.end_ms + offset), std::max<int64_t> (0, start - preroll)};
}

/* Cursor indices refer to the unfiltered file. Keep a cursor when parked in
 * the lead-in, even when multiple targets share the same sample (including 0).
 * A manual seek outside the last lead-in / line reanchors at the playhead.
 * No wrap. Operations: +/-1 step, 2 select the current or next line,
 * 3 repeat the exact previously chosen row even after rolling past it. */
struct Cursor {
	size_t index = SIZE_MAX;
	int64_t from = -1;
	int64_t requested_at = 0;
	bool range_only = false;

	size_t choose (const std::vector<Cue>& all, const std::vector<size_t>& ids, int op,
	               int64_t pos, int64_t offset, int64_t preroll, int64_t now) const
	{
		auto bounds = [&] (size_t id) { return span (all[id], offset, preroll); };
		auto last = std::lower_bound (ids.begin (), ids.end (), index);
		/* Do not reinterpret a repeat as "nearest" after a take. The
		 * controller clears these anchors on manual locates and edits. */
		if (op == 3) {
			return last != ids.end () && *last == index && index < all.size () ? index : SIZE_MAX;
		}
		if (last != ids.end () && *last == index) {
			const auto cue = bounds (index);
			/* Range selection leaves the transport where it was. Keep its
			 * anchor until the user moves, regardless of key repeat speed. */
			const bool pending = pos == from && (range_only || (now >= requested_at && now - requested_at < 250));
			if (pending || (pos >= cue.locate && pos < cue.end)) {
				if (op == 2) {
					return index;
				}
				if (op > 0) {
					return ++last == ids.end () ? SIZE_MAX : *last;
				}
				return last == ids.begin () ? SIZE_MAX : *--last;
			}
		}

		auto it = std::lower_bound (ids.begin (), ids.end (), pos,
			[&] (size_t i, int64_t when) { return bounds (i).start < when; });
		if (op < 0) {
			return it == ids.begin () ? SIZE_MAX : *--it;
		}
		if (op == 2 && it != ids.begin () && (it == ids.end () || bounds (*it).start != pos)) {
			for (auto j = it; j != ids.begin ();) {
				if (bounds (*--j).end > pos) {
					return *j;
				}
			}
		}
		return it == ids.end () ? SIZE_MAX : *it;
	}
};

} // namespace Dubbing
