// SPDX-License-Identifier: GPL-3.0-or-later
#include <cassert>
#include <iostream>
#include <ytkmm/main.h>
#include "dub_cue_page.h"

using namespace Dubbing;

int main ()
{
	// Register wrappers only. No display, Gtk::Main instance or widgets.
	Gtk::Main::init_gtkmm_internals ();
	CuePage page;
	const auto store = page.model;
	size_t changed = 0;
	store->signal_row_changed ().connect ([&] (const Gtk::TreePath&, const Gtk::TreeIter&) { ++changed; });

	std::vector<Cue> rows;
	// Exact ties throughout. The Rust bridge must keep the original order.
	std::string ass = "[Events]\nFormat: Start, End, Name, Text\n";
	for (int n = 0; n < 100000; ++n) {
		ass += "Dialogue: 0:00:00.00,0:00:01.00,";
		ass += n % 2 ? "Голос" : "Шум";
		ass += ",<текст> " + std::to_string (n) + "\n";
	}
	std::string error;
	CueBook::Indices all;
	assert (parse (ass, rows, error) && error.empty () && rows.size () == 100000);
	assert (filter ("", rows, all, error) && all.size () == 100000);
	CueBook book (rows);
	book.reset (all);
	auto render = [&] (const std::string& text, const std::string& actor, size_t number, size_t active = SIZE_MAX) {
		book.search (text, actor);
		book.scan (rows.size ());
		page.render (book, rows, number, -250, active);
		assert (store == page.model);
		assert (store->children ().size () <= CueBook::page_size);
	};
	render ("", "", 0);
	assert (store->children ().size () == 200);
	assert (book.active (250) == 99999 && book.active (1000) == SIZE_MAX);
	assert (store->children ()[0].get_value (page.start) == "-00:00:00.250");
	assert (store->children ()[0].get_value (page.tooltip) == "&lt;текст&gt; 0");
	changed = 0;
	render ("тек", "", 0);
	assert (!changed);
	render ("текст", "", 0, 155);
	assert (changed == 1 && store->children ()[155].get_value (page.weight) == Pango::WEIGHT_BOLD);
	page.set_weight (155, Pango::WEIGHT_NORMAL);
	assert (changed == 2);
	render ("", "ГОЛ", 249);
	assert (store->children ()[199].get_value (page.text) == "<текст> 99999");
	render ("99999", "гол", 0);
	assert (store->children ().size () == 1);
	assert (book.source (0, 0) == 99999);
	assert (store->children ()[0].get_value (page.text) == rows[book.source (0, 0)].text);
	render ("99999", "шум", 0);
	assert (store->children ().empty ());
	render ("", "", 0);
	CueBook::Indices role;
	assert (filter ("^Голос$", rows, role, error) && role.size () == 50000);
	book.reset (role);
	render ("9999", "ол", 0);
	assert (book.source (0, 0) == 9999);
	for (size_t n = 0; n < store->children ().size (); ++n) {
		const auto id = book.source (0, n);
		assert (id % 2 && store->children ()[n].get_value (page.text) == rows[id].text);
	}
	book.reset (all);
	render ("", "", 0);
	rows[0].text = "новый документ";
	page.invalidate ();
	render ("", "", 0);
	assert (store->children ()[0].get_value (page.text) == rows[0].text);
	std::cout << "PASS 100000 ASS rows via Rust, regex + local search: stable Gtk::ListStore, bounded rows, change signals, source replacement\n";
}
