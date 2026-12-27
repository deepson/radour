/* DAW Lab. SPDX-License-Identifier: GPL-3.0-or-later */
#pragma once

#include <array>
#include <cfenv>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <locale>
#include <string>
#include <utility>
#include <vector>

#include "ardour/libardour_visibility.h"

namespace ARDOUR {

/* A playlist commonly repeats four short curves: fade in/out and their
 * inverses. Reuse only the events text during this one walk of the playlist.
 * No references to the original objects, XML nodes or state flags are kept.
 * The TLS slot is shared within libardour and private to this library. */
class LIBARDOUR_LOCAL FadeEventCache final
{
public:
	FadeEventCache () : _previous (slot ()) { slot () = this; }
	~FadeEventCache () { slot () = _previous; }

	FadeEventCache (FadeEventCache const&) = delete;
	FadeEventCache& operator= (FadeEventCache const&) = delete;

	static FadeEventCache* current () { return slot (); }

	static constexpr size_t max_points = 64;

	/* Called with exactly the same event list lock as the serializer. */
	template <class Events, class Render>
	std::string text (Events const& events, Render render)
	{
		if (events.empty () || events.size () > max_points || std::locale () != std::locale::classic ()
		    || std::fegetround () != FE_TONEAREST) {
			return render ();
		}

		for (auto const& entry : _entries) {
			if (entry.matches (events)) {
				return entry.text;
			}
		}

		Entry fresh;
		fresh.points.reserve (events.size ());
		for (auto const* event : events) {
			fresh.points.push_back ({event->when.val (), event->value, event->when.is_beats ()});
		}
		fresh.text = render ();
		auto& entry = _entries[_next];
		entry       = std::move (fresh);
		_next       = (_next + 1) % _entries.size ();
		return entry.text;
	}

private:
	static FadeEventCache*& slot ()
	{
		static thread_local FadeEventCache* active = nullptr;
		return active;
	}

	struct Point {
		int64_t time;
		double  value;
		bool    beats;
	};

	struct Entry {
		std::vector<Point> points;
		std::string        text;

		template <class Events>
		bool matches (Events const& events) const
		{
			if (points.size () != events.size ()) {
				return false;
			}
			auto point = points.begin ();
			for (auto const* event : events) {
				/* The ordinary comparisons equate a0 with b0, and -0.0
				 * with +0.0. Their text representations are distinct. */
				if (point->time != event->when.val () || point->beats != event->when.is_beats ()
				    || std::memcmp (&point->value, &event->value, sizeof (double)) != 0) {
					return false;
				}
				++point;
			}
			return true;
		}
	};

	FadeEventCache*      _previous;
	std::array<Entry, 4> _entries;
	std::size_t          _next = 0;
};

} // namespace ARDOUR
