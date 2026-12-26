// SPDX-License-Identifier: GPL-3.0-or-later
// Run with python3 tools/lab/test_dub_canvas.py after building libcanvas.
#include <cstring>
#include <glibmm/init.h>
#include <pangomm/init.h>
#include <pango/pangocairo.h>
#include "canvas/scroll_group.h"
#include "canvas/rectangle.h"
#include "dub_canvas.h"
#include "test_canvas.h"

/* Keep Waf's NDEBUG setting for ABI-sensitive Ardour headers. */
#undef NDEBUG
#include <cassert>

using namespace ArdourCanvas;

uint32_t pixel (const Cairo::RefPtr<Cairo::ImageSurface>& image, int x, int y)
{
	return reinterpret_cast<const uint32_t*> (image->get_data () + image->get_stride () * y)[x];
}

static bool same_area (const Cairo::RefPtr<Cairo::ImageSurface>& a, const Cairo::RefPtr<Cairo::ImageSurface>& b,
                       int left, int top, int right, int bottom)
{
	for (int y = top; y < bottom; ++y) {
		for (int x = left; x < right; ++x) {
			if (pixel (a, x, y) != pixel (b, x, y)) {
				return false;
			}
		}
	}
	return true;
}

int main ()
{
	Glib::init ();
	Pango::init ();
	TestCanvas cv;
	ScrollGroup scroll (cv.root (), ScrollGroup::ScrollsHorizontally);
	cv.add_scroller (scroll);
	Container track (&scroll), lane (&scroll);
	lane.set_y_position (100);
	Rectangle base (&track);
	base.set (Rect (0, 0, COORD_MAX, 100));
	base.set_fill_color (0x3c4862ff);
	base.set_outline (false);
	Dubbing::CueCanvas overlay (&track, false), strip (&lane, true);
	const Pango::FontDescription font ("Sans 10");
	for (auto item : {&overlay, &strip}) {
		assert (item->ignore_events ());
		item->set_cues ({{50, 400, "Анна", "Ты здесь?"}, {430, 890, "Павел", "Да"}, {458, 670, "Никита", "И я"}},
		                {1, 0, 2}, 50, 48000);
		item->set_view (48, 100, false, false, font);
		item->set_active (1);
	}
	std::vector<const Item*> hits;
	cv.root ()->add_items_at_point (Duple (120, 50), hits);
	assert (std::find (hits.begin (), hits.end (), &overlay) == hits.end ());
	assert (std::find (hits.begin (), hits.end (), &base) != hits.end ());
	auto a = cv.draw ();
	auto b = cv.draw (43);
	assert (!std::memcmp (a->get_data (), b->get_data (), a->get_stride () * a->get_height ()));
	assert (pixel (a, 99, 50) == pixel (a, 10, 50) && pixel (a, 100, 50) != pixel (a, 10, 50));
	assert (pixel (a, 449, 50) != pixel (a, 10, 50) && pixel (a, 450, 50) == pixel (a, 10, 50));
	/* After the 50 ms offset the first line is [4800,21600).
	 * Boundary contact alone must leave it untouched. */
	strip.set_takes (Dubbing::TakeIndex ({{0, 4800}, {21600, 23040}}));
	assert (same_area (a, cv.draw (), 0, 0, 1000, 200));
	const Dubbing::TakeIndex one ({{4799, 4801}});
	overlay.set_takes (one);
	strip.set_takes (one);
	auto take = cv.draw ();
	assert (same_area (a, take, 0, 0, 1000, 100));
	assert (!same_area (a, take, 415, 105, 448, 195));
	assert (same_area (a, take, 450, 100, 1000, 200));
	cv.invalidations = 0;
	strip.set_takes (one);
	assert (!cv.invalidations);
	strip.set_takes (Dubbing::TakeIndex ({{4800, 21600}, {21599, 30000}}));
	auto stacked = cv.draw ();
	assert (!same_area (take, stacked, 415, 105, 448, 195));
	assert (!same_area (take, stacked, 905, 104, 938, 148)); // active row
	assert (!same_area (take, stacked, 685, 152, 718, 198)); // overlapping row
	assert (same_area (stacked, cv.draw (31), 0, 0, 1000, 200));
	cv.scroll_to (30, 0);
	assert (same_area (cv.draw (), cv.draw (43), 0, 0, 1000, 200));
	cv.scroll_to (0, 0);
	strip.set_view (960, 40, true, true, font);
	auto narrow = cv.draw ();
	strip.set_takes (Dubbing::TakeIndex ());
	auto empty = cv.draw ();
	assert (!same_area (narrow, empty, 14, 110, 21, 130)); // dot
	assert (same_area (narrow, empty, 22, 100, 25, 140)); // stays inside
	strip.set_view (48, 100, false, false, font);
	assert (same_area (a, cv.draw (), 0, 0, 1000, 200));

	cv.scroll_to (30, 0);
	auto c = cv.draw ();
	for (int y : {50, 150}) {
		assert (pixel (c, 70, y) == pixel (a, 100, y) && pixel (c, 69, y) == pixel (a, 99, y));
	}
	cv.scroll_to (0, 0);
	overlay.set_view (96, 50, true, true, font);
	auto d = cv.draw ();
	assert (pixel (d, 50, 35) != pixel (d, 49, 35) && pixel (d, 50, 55) == pixel (d, 49, 55));
	cv.invalidations = 0;
	overlay.set_active (0);
	overlay.set_active (0);
	assert (cv.invalidations == 2);
	overlay.set_active (SIZE_MAX);
	assert (cv.invalidations == 3);
	/* Replace the filter and shift the remaining cue through session zero.
	 * An existing count must not transfer by row number. */
	strip.set_takes (one);
	strip.set_cues ({{0, 100, "", "Hidden"}, {100, 400, "", "Clipped"}}, {1}, -200, 48000);
	auto clipped = cv.draw ();
	strip.set_takes (Dubbing::TakeIndex ({{-1000, 0}, {9600, 12000}}));
	assert (same_area (clipped, cv.draw (), 0, 100, 1000, 200));
	strip.set_takes (Dubbing::TakeIndex ({{0, 1}}));
	assert (!same_area (clipped, cv.draw (), 165, 105, 198, 195));
	track.hide ();
	assert (pixel (cv.draw (), 60, 30) == 0);
}
