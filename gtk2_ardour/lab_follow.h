// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once

#include <algorithm>
#include <cmath>
#include <cstdint>

/* UI-only. Positions and page widths are samples, time is monotonic microseconds.
 * A page turn follows the moving cursor. A seek has a fixed destination, even
 * with the transport stopped (e.g. selecting a distant line of dialogue). */
class LabFollow {
public:
	using Position = std::int64_t;

	void cancel () { mode = Idle; }

	void interrupt (Position now_us)
	{
		mode = Manual;
		began = now_us;
	}

	bool seeking () const { return mode == Seek; }

	// A paused locate may land just inside the viewport while the actual
	// line starts off screen. Keep the transport at the lead-in and frame
	// both points if they fit. The asynchronous Located acknowledges the
	// lead-in, not the visual centre, and must not cancel the animation.
	void seek_cue (Position left, Position page, Position locate, Position line, Position now_us)
	{
		cancel ();
		if (page > 1 && left >= 0 && locate >= left && locate - left < page &&
		    line >= locate && line - left >= page) {
			seek (left, page, line, now_us);
			acknowledge = locate;
			if (line - locate < page) {
				target = line - (line - locate) / 2;
			}
		} else {
			seek (left, page, locate, now_us);
		}
	}

	void seek (Position left, Position page, Position dest, Position now_us)
	{
		// The cue command and Session::Located can report the same jump.
		if (seeking () && left >= 0 && acknowledge == dest && width == page && now_us >= began) {
			expected = left;
			return;
		}
		cancel ();
		if (page <= 1 || now_us < 0 || dest < 0 || left < 0 || (dest >= left && dest - left < page)) {
			return;
		}
		start = expected = left;
		width = page;
		acknowledge = target = dest;
		began = now_us;
		mode = Seek;
	}

	Position origin (Position left, Position page, Position cursor, int sign, Position now_us, Position session_end = 0)
	{
		if (page <= 1 || left < 0 || now_us < 0) {
			cancel ();
			return left;
		}

		// set_horizontal_position() rounds down after a pixel round trip.
		if ((mode == Seek || mode == Page) && (page != width || left - expected < -1 || left - expected > 1 || now_us < began)) {
			cancel ();
			return left;
		}

		if (mode == Manual) {
			if (began >= 0 && now_us >= began && now_us - began < 1200000) {
				return left;
			}
			cancel ();
			if (sign) {
				seek (left, page, cursor, now_us);
			}
		}

		if (seeking ()) {
			return interpolate (bounded_origin (target, page / 2, page, session_end), now_us, 240000);
		}

		if (!sign || cursor < 0) {
			cancel ();
			return left;
		}

		const Position delta = cursor - left;
		const Position margin = std::max<Position> (1, page / 5);
		const Position end = bounded_origin (cursor, sign > 0 ? margin : page - margin, page, session_end);

		if (mode == Page && (direction != sign || now_us - began > 500000 ||
		                     (sign > 0 ? cursor < previous : cursor > previous))) {
			cancel ();
		}
		if (mode == Idle) {
			if (delta < 0 || delta >= page) {
				return end; // loop or a whole page traversed in one tick
			}
			if (sign > 0 ? delta < page - margin || end <= left : delta > margin || end >= left) {
				return left;
			}
			began = now_us;
			start = left;
			width = page;
			direction = sign;
			mode = Page;
		}

		previous = cursor;
		Position value = interpolate (end, now_us, 320000);
		// Editing the end marker mid-turn must not reverse the scroll.
		value = sign > 0 ? std::max (left, value) : std::min (left, value);
		// Keep the playhead visible even at high zoom or shuttle speed.
		value = std::min (cursor, std::max (cursor - page + 1, value));
		if (!value && sign < 0) {
			cancel ();
		}
		expected = value;
		return value;
	}

private:
	static Position bounded_origin (Position pos, Position offset, Position page, Position session_end)
	{
		// Leave room for the end marker. Recording and cues can extend
		// beyond the session range, which is not a hard transport limit.
		Position result = std::max<Position> (0, pos - offset);
		if (session_end > 0 && pos <= session_end) {
			const Position last = session_end - (page - std::max<Position> (1, page / 10));
			result = std::min (result, std::max<Position> (0, last));
		}
		return result;
	}

	Position interpolate (Position end, Position now_us, Position duration)
	{
		const Position elapsed = now_us - began;
		if (elapsed >= duration) {
			cancel ();
			return end;
		}
		const double t = double (elapsed) / duration;
		const double eased = t * t * (3. - 2. * t);
		expected = start + std::llround (double (end - start) * eased);
		return expected;
	}

	enum { Idle, Page, Seek, Manual } mode = Idle;
	Position start = 0, expected = 0, width = 0, began = 0, previous = 0, target = 0;
	Position acknowledge = 0;
	int direction = 0;
};
