/* SPDX-License-Identifier: GPL-3.0-or-later */
#pragma once

#include <algorithm>
#include <cmath>
#include <cstdio>
#include <functional>
#include <queue>
#include <unordered_map>
#include <utility>
#include <vector>

#include <pangomm/layout.h>

#include "canvas/canvas.h"
#include "canvas/debug.h"
#include "canvas/item.h"
#include "dub_cues.h"
#include "dub_canvas_takes.h"

namespace Dubbing {

/* A single passive canvas item per assigned track. The canvas scroll group
 * translates the local timeline origin, just as it does for audio regions.
 * Only intervals in the damaged area need drawing or Pango layouts.
 */
class CueCanvas final : public ArdourCanvas::Item
{
	using Rect = ArdourCanvas::Rect;
	struct Span {
		size_t      index;
		double      start;   // session samples
		double      end;
		std::string label;
		std::string times;
		double      latest_end = 0;
		size_t      row = 0;
		size_t      rows = 1;
		size_t      takes = 0;
	};

public:
	CueCanvas (ArdourCanvas::Item* parent, bool lane)
		: ArdourCanvas::Item (parent)
		, _lane (lane)
	{
		CANVAS_DEBUG_NAME (this, "Dubbing cues");
		set_ignore_events (true);
	}

	void set_cues (const std::vector<Cue>& cues, const std::vector<size_t>& indices, int64_t offset_ms, double rate)
	{
		_spans.clear ();
		_positions.clear ();
		_active = SIZE_MAX;
		_spans.reserve (indices.size ());

		for (size_t index : indices) {
			if (index >= cues.size ()) {
				continue;
			}
			const Cue& cue = cues[index];
			const double from = std::max (0., double (cue.start_ms) + offset_ms);
			const double to = double (cue.end_ms) + offset_ms;
			if (to <= from) {
				continue;
			}
			std::string label = cue.actor;
			if (!label.empty () && !cue.text.empty ()) {
				label += "  ·  ";
			}
			label += cue.text;
			std::replace (label.begin (), label.end (), '\n', ' ');
			std::replace (label.begin (), label.end (), '\r', ' ');
			_spans.push_back ({index, std::round (from * rate / 1000.), std::round (to * rate / 1000.),
			                   std::move (label), _lane ? timestamp (from) + " – " + timestamp (to) : std::string ()});
		}

		std::stable_sort (_spans.begin (), _spans.end (), [] (const Span& a, const Span& b) { return a.start < b.start; });
		index_spans ();
		redraw ();
	}

	void set_takes (const TakeIndex& index)
	{
		if (!_lane) {
			return;
		}
		bool changed = false;
		for (Span& s : _spans) {
			const size_t n = index.count (s.start, s.end);
			if (n != s.takes) {
				s.takes = n;
				changed = true;
			}
		}
		if (changed) {
			redraw ();
		}
	}

	void set_view (double samples_per_pixel, double h, bool selected, bool muted, const Pango::FontDescription& font)
	{
		_spp = std::max (1., samples_per_pixel);
		_selected = selected;
		_muted = muted;
		_font = font;
		h = std::max (1., h);
		if (_height == h) {
			redraw ();
			return;
		}
		begin_change ();
		_height = h;
		set_bbox_dirty ();
		end_change ();
	}

	void set_active (size_t index)
	{
		auto found = _positions.find (index);
		size_t next = found == _positions.end () ? SIZE_MAX : found->second;
		if (next == _active) {
			return;
		}
		invalidate_span (_active);
		_active = next;
		invalidate_span (_active);
	}

	/* Smart mode also queries canvas geometry directly, outside GTK picking. */
	bool covers (const ArdourCanvas::Duple&) const override { return false; }

	void compute_bounding_box () const override
	{
		_bounding_box = Rect (0, 0, ArdourCanvas::COORD_MAX, _height);
		set_bbox_clean ();
	}

	void render (const Rect& area, Cairo::RefPtr<Cairo::Context> cr) const override
	{
		const auto origin = window_origin ();
		const Rect clip = area.intersection (Rect (origin.x, origin.y, _canvas->width (), origin.y + _height));
		if (clip.width () <= 0 || clip.height () <= 0) {
			return;
		}
		cr->save ();
		cr->rectangle (clip.x0, clip.y0, clip.width (), clip.height ());
		cr->clip ();
		if (_lane) {
			cr->set_source_rgb (0.075, 0.095, 0.12);
			cr->paint ();
		}

		const double left = (clip.x0 - origin.x - 1) * _spp;
		const double right = (clip.x1 - origin.x + 1) * _spp;
		auto it = std::lower_bound (_spans.begin (), _spans.end (), left,
		                            [] (const Span& span, double x) { return span.latest_end < x; });
		Glib::RefPtr<Pango::Layout> layout;
		const Span* active = nullptr;
		double last_column = -1.;
		for (; it != _spans.end () && it->start < right; ++it) {
			if (it->end < left) {
				continue;
			}
			if (size_t (it - _spans.begin ()) == _active) {
				active = &*it;
			} else {
				/* At session overview zoom many cues share a single pixel.
				 * Paint a full-height column only once, without stacking alpha. */
				if (it->rows == 1 && it->end - it->start <= _spp) {
					const double column = std::round (it->start / _spp);
					if (column == last_column) {
						continue;
					}
					last_column = column;
				}
				draw (*it, origin, cr, layout, false);
			}
		}
		if (active) {
			draw (*active, origin, cr, layout, true);
		}
		cr->restore ();
	}

private:
	static std::string timestamp (double ms)
	{
		const int64_t n = ms >= double (INT64_MAX) ? INT64_MAX : static_cast<int64_t> (ms);
		char buf[48];
		std::snprintf (buf, sizeof buf, "%02lld:%02d:%02d.%03d", static_cast<long long> (n / 3600000),
		               int (n / 60000 % 60), int (n / 1000 % 60), int (n % 1000));
		return buf;
	}

	/* A prefix maximum preserves long overlapping cues when looking up
	 * the left edge. Split only overlapping groups into parallel rows. */
	void index_spans ()
	{
		using Row = std::pair<double, size_t>; // end sample, row
		std::priority_queue<Row, std::vector<Row>, std::greater<Row>> rows;
		double latest = 0;
		size_t first = 0;
		for (size_t i = 0; i < _spans.size (); ++i) {
			Span& span = _spans[i];
			_positions[span.index] = i;
			span.latest_end = latest = std::max (latest, span.end);
			if (!rows.empty () && rows.top ().first <= span.start) {
				span.row = rows.top ().second;
				rows.pop ();
			} else {
				span.row = rows.size ();
			}
			rows.emplace (span.end, span.row);
			if (i + 1 == _spans.size () || _spans[i + 1].start >= latest) {
				for (; first <= i; ++first) {
					_spans[first].rows = rows.size ();
				}
				rows = {};
			}
		}
	}

	void invalidate_span (size_t pos)
	{
		if (pos != SIZE_MAX && visible ()) {
			const Span& s = _spans[pos];
			_canvas->request_redraw (item_to_window (Rect (s.start / _spp - 2, 0, s.end / _spp + 2, _height)));
		}
	}

	void draw (const Span& s, const ArdourCanvas::Duple& origin, const Cairo::RefPtr<Cairo::Context>& cr,
	           Glib::RefPtr<Pango::Layout>& layout, bool active) const
	{
		/* Clamp before passing coordinates to Cairo. Keep labels anchored
		 * to the viewport, never to the edge of a partial repaint. */
		const double start = origin.x + std::round (s.start / _spp);
		const double end = std::max (start + 1, origin.x + std::round (s.end / _spp));
		const double x = std::max (-3., start);
		const double w = std::min (_canvas->width () + 3, end) - x;
		const double row = _height / s.rows;
		const double y = origin.y + std::floor (s.row * row) + (row >= 8 ? 2 : 0);
		const double h = std::max (1., std::floor (row) - (row >= 8 ? 4 : 0));
		if (w <= 0) {
			return;
		}

		const double alpha = _muted ? 0.48 : 1.;
		const double r = active ? 1. : 0.24;
		const double g = active ? 0.76 : 0.87;
		const double b = active ? 0.29 : 0.84;
		const double edge = active || _selected ? 2. : 1.;
		cr->rectangle (x, y, w, h);
		if (w <= 2 * edge || h <= 2 * edge) {
			cr->set_source_rgba (r, g, b, alpha * (active ? 1. : 0.65));
			cr->fill ();
			return;
		}
		cr->set_source_rgba (r, g, b, alpha * (_lane ? 0.20 : active ? 0.24 : 0.12));
		cr->fill ();
		cr->rectangle (x + edge / 2, y + edge / 2, w - edge, h - edge);
		cr->set_source_rgba (r, g, b, alpha * (active || _selected ? 1. : 0.88));
		cr->set_line_width (edge);
		cr->stroke ();

		const double label_x = std::max (0., x) + 5;
		double available = std::min (_canvas->width (), end) - label_x - 5;
		const bool text = available >= 20 && h >= 12;
		if (text && !layout) {
			layout = Pango::Layout::create (_canvas->get_pango_context ());
			layout->set_font_description (_font);
			layout->set_single_paragraph_mode (true);
			layout->set_ellipsize (Pango::ELLIPSIZE_END);
		}
		if (s.takes && available >= 0 && h >= 8) {
			/* Reserve space at the right edge. Never ellipsize a count
			 * or replace a readable line of dialogue with a number. */
			const double right = label_x + available;
			cr->set_source_rgba (0.82, 0.79, 1., alpha);
			int cw = 0, ch = 0;
			if (text && available >= 30) {
				layout->set_width (-1);
				layout->set_text ("×" + std::to_string (s.takes));
				layout->get_pixel_size (cw, ch);
			}
			if (cw && cw + 26 <= available && ch + 2 * edge <= h) {
				cr->move_to (right - cw, y + std::floor ((h - ch) / 2));
				layout->show_in_cairo_context (cr);
				available -= cw + 6;
			} else {
				cr->arc (right, y + std::floor (h / 2), 2., 0., 2 * G_PI);
				cr->fill ();
				available -= 4;
			}
		}
		if (!text) {
			return;
		}
		layout->set_width (int (available) * PANGO_SCALE);
		layout->set_text (s.label);
		int tw, th;
		layout->get_pixel_size (tw, th);
		if (th + 2 * edge > h) {
			return;
		}
		const bool times = _lane && 2 * th + 4 + 2 * edge <= h && available > 6 * th;
		const double ty = _lane ? y + std::floor ((h - (times ? 2 * th + 2 : th)) / 2) : y + edge;
		if (!_lane) {
			cr->set_source_rgba (0.025, 0.055, 0.08, alpha * 0.86);
			cr->rectangle (label_x - 3, ty, tw + 6, th);
			cr->fill ();
		}
		cr->set_source_rgba (1., 1., 1., alpha);
		cr->move_to (label_x, ty);
		layout->show_in_cairo_context (cr);
		if (times) {
			layout->set_text (s.times);
			if (layout->is_ellipsized ()) {
				layout->set_text (s.times.substr (0, s.times.find (' ')));
			}
			cr->set_source_rgba (r, g, b, alpha);
			cr->move_to (label_x, ty + th + 2);
			layout->show_in_cairo_context (cr);
		}
	}

	const bool _lane;
	std::vector<Span> _spans;
	std::unordered_map<size_t, size_t> _positions;
	size_t _active = SIZE_MAX;
	double _spp = 1;
	double _height = 1;
	bool _selected = false;
	bool _muted = false;
	Pango::FontDescription _font;
};

} // namespace Dubbing
