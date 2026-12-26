// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once
#include <pangomm/init.h>
#include <pango/pangocairo.h>
#include "canvas/canvas.h"

namespace ArdourCanvas {
/* Use Ardour's actual item tree and scroll transforms, with an image surface
 * instead of a GTK window. No display, sound card or running session needed. */
class TestCanvas final : public Canvas {
public:
	int invalidations = 0;
	void request_redraw (const Rect&) override { ++invalidations; }
	void request_size (Duple) override {}
	void grab (Item*) override {}
	void ungrab () override {}
	void queue_resize () override {}
	void focus (Item*) override {}
	void unfocus (Item*) override {}
	Rect visible_area () const override { return Rect (0, 0, width (), height ()); }
	Coord width () const override { return 1000; }
	Coord height () const override { return 200; }
	bool get_mouse_position (Duple&) const override { return false; }
	void re_enter () override {}
	void pick_current_item (int) override {}
	void pick_current_item (const Duple&, int) override {}
	Glib::RefPtr<Pango::Context> get_pango_context () override {
		return Glib::wrap (pango_font_map_create_context (pango_cairo_font_map_get_default ()));
	}

	Cairo::RefPtr<Cairo::ImageSurface> draw (int step = 1000) {
		auto image = Cairo::ImageSurface::create (Cairo::FORMAT_ARGB32, width (), height ());
		auto cr = Cairo::Context::create (image);
		for (int x = 0; x < width (); x += step) {
			cr->save ();
			cr->rectangle (x, 0, step, height ());
			cr->clip ();
			render (Rect (x, 0, x + step, height ()), cr);
			cr->restore ();
		}
		image->flush ();
		return image;
	}
};

} // namespace ArdourCanvas
