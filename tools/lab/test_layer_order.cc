// SPDX-License-Identifier: GPL-3.0-or-later
// Run with python3 tools/lab/test_layer_order.py after building libcanvas.
#include <algorithm>
#include <iostream>
#include <random>
#include <glibmm/init.h>
#include "canvas/rectangle.h"
#include "test_canvas.h"
#include "layer_order.h"

#undef NDEBUG
#include <cassert>

using namespace ArdourCanvas;

struct View {
	unsigned value;
	bool valid;
	Item* group;
	Item* ghost;
	unsigned layer () const { return value; }
	View* region () { return this; }
	bool is_valid () const { return valid; }
	void visual_layer_on_top () {
		group->raise_to_top ();
		ghost->raise_to_top ();
	}
};

int main ()
{
	Glib::init ();
	Pango::init ();
	TestCanvas canvas;
	std::mt19937 rng (42);
	for (unsigned trial = 0; trial < 500; ++trial) {
		Container main (canvas.root ()), drag (canvas.root ()), ghosts (canvas.root ());
		std::list<View*> views, valid, order;
		const unsigned n = trial % 49;
		for (unsigned i = 0; i < n; ++i) {
			auto* group = new Rectangle (&main);
			if (rng () % 4 == 0) {
				group->reparent (&drag);
			}
			if (rng () % 5 == 0) {
				new Rectangle (&main); // unrelated helper
			}
			auto* ghost = new Rectangle (&ghosts);
			ghost->hide ();
			auto* v = new View {unsigned (rng () % (1 + trial % 7)), rng () % 8 != 0, group, ghost};
			views.push_front (v);
		}
		/* The original StreamView insertion rules, including equal-layer ties. */
		for (auto* v : views) {
			if (!v->valid) {
				continue;
			}
			valid.push_back (v);
			if (order.empty () || v->value <= order.front ()->value) {
				order.push_front (v);
			} else if (v->value >= order.back ()->value) {
				order.push_back (v);
			} else {
				order.insert (std::find_if (order.begin (), order.end (), [v] (View* p) { return p->value >= v->value; }), v);
			}
		}
		std::map<Item*, std::list<Item*>> expected;
		for (auto* parent : {&main, &drag, &ghosts}) {
			expected[parent] = parent->items ();
		}
		for (auto* v : order) {
			for (auto* item : {v->group, v->ghost}) {
				auto& siblings = expected.at (item->parent ());
				siblings.remove (item);
				siblings.push_back (item);
			}
		}
		for (int pass = 0; pass < 2; ++pass) {
			Editing::raise_region_views (views);
			assert (views == valid);
			for (const auto& pair : expected) {
				assert (pair.first->items () == pair.second);
				for (auto* item : pair.second) {
					assert (item->parent () == pair.first);
					assert (item->visible () == (pair.first != &ghosts));
				}
			}
		}
		for (auto* v : views) {
			delete v;
		}
	}
	std::cout << "PASS  500 layer orders, ties, ghosts, helpers and reparented views\n";
}
