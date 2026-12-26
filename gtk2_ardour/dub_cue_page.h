/* SPDX-License-Identifier: GPL-3.0-or-later */
#pragma once

#include <cstdio>
#include <cstdlib>
#include <glibmm/markup.h>
#include <pangomm/fontdescription.h>
#include <ytk/gtkliststore.h>
#include <ytkmm/liststore.h>

#include "dub_cuebook.h"

namespace Dubbing {

/* Keep the same ListStore across all queries. With unchanged source and
 * offset, an unchanged slot needs no string conversion or GTK signal. */
struct CuePage : Gtk::TreeModel::ColumnRecord {
	Gtk::TreeModelColumn<std::string> start, end, actor, text, tooltip;
	Gtk::TreeModelColumn<int> weight;
	Glib::RefPtr<Gtk::ListStore> model;

	CuePage ()
	{
		add (start);
		add (end);
		add (actor);
		add (text);
		add (tooltip);
		add (weight);
		model = Gtk::ListStore::create (*this);
	}

	void invalidate () { _slots.clear (); }

	void set_weight (size_t n, int value)
	{
		if (n < _slots.size () && _slots[n].weight != value) {
			_slots[n].weight = value;
			model->children ()[n][weight] = value;
		}
	}

	void render (const CueBook& book, const std::vector<Cue>& rows, size_t page, int64_t offset, size_t active)
	{
		auto slot = model->children ().begin ();
		size_t n = 0;
		for (; n < CueBook::page_size; ++n) {
			const auto id = book.source (page, n);
			if (id == SIZE_MAX) {
				break;
			}
			const int style = id == active ? Pango::WEIGHT_BOLD : Pango::WEIGHT_NORMAL;
			if (n < _slots.size () && _slots[n].id == id && _offset == offset) {
				set_weight (n, style);
			} else {
				if (!slot) {
					slot = model->append ();
				}
				const auto& cue = rows[id];
				gtk_list_store_set (model->gobj (), slot.gobj (),
				                    start.index (), time_label (cue.start_ms + offset).c_str (),
				                    end.index (), time_label (cue.end_ms + offset).c_str (),
				                    actor.index (), cue.actor.c_str (), text.index (), cue.text.c_str (),
				                    tooltip.index (), Glib::Markup::escape_text (cue.text).c_str (),
				                    weight.index (), style, -1);
				if (n == _slots.size ()) {
					_slots.push_back ({id, style});
				} else {
					_slots[n] = {id, style};
				}
			}
			++slot;
		}
		while (slot) {
			slot = model->erase (slot);
		}
		_slots.resize (n);
		_offset = offset;
	}

private:
	struct Slot {
		size_t id;
		int weight;
	};
	std::vector<Slot> _slots;
	int64_t _offset = 0;

	static std::string
	time_label (int64_t ms)
	{
		const int64_t t = std::abs (ms);
		char          text[40];
		std::snprintf (text, sizeof (text), "%s%02lld:%02d:%02d.%03d", ms < 0 ? "-" : "",
		               static_cast<long long> (t / 3600000), int (t / 60000 % 60), int (t / 1000 % 60), int (t % 1000));
		return text;
	}
};

} // namespace Dubbing
