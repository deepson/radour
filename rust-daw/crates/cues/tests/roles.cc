/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Standalone Rust C bridge + GTK cue-book regression. Does not launch GTK. */
#include "dub_cuebook.h"

#include <cassert>
#include <cstdio>

int
main ()
{
	constexpr size_t count = 100000;
	constexpr size_t groups = count / 4;
	const std::string role = "Ника [1]+";
	std::string input = "[Events]\r\nFormat: X, Name, Text, Start, End, Style\r\n";
	input.reserve (count * 90);
	for (size_t group = 0; group < groups; ++group) {
		/* Two lines for our role, one unnamed, one for a different role.
		 * Leave a gap after both short lines for the long first line. */
		const int cs = 1 + 4 * group;
		for (int part = 0; part < 4; ++part) {
			const auto end = !group && !part ? 110000 : cs + (part ? 1 : 2);
			char times[80];
			std::snprintf (times, sizeof (times), ",0:%02d:%02d.%02d,0:%02d:%02d.%02d,Base\r\n",
			               cs / 6000, cs / 100 % 60, cs % 100, end / 6000, end / 100 % 60, end % 100);
			input += "Dialogue: " + std::to_string (4 * group + part) + ",";
			input += part < 2 ? role : (part == 2 ? "" : "Ника 1");
			input += ",{\\i1}Да, тут{\\i0}\\Nещё";
			input += times;
		}
	}
	std::vector<Dubbing::Cue> rows;
	std::vector<size_t> ids;
	std::string message;
	assert (Dubbing::parse (input, rows, message) && message.empty () && rows.size () == count);
	assert (Dubbing::filter ("", rows, ids, message) && ids.size () == count);
	assert (Dubbing::filter ("^$", rows, ids, message) && ids.size () == groups);
	for (size_t g = 0; g < groups; ++g) {
		assert (ids[g] == 4 * g + 2);
	}
	assert (Dubbing::filter ("^Нет$", rows, ids, message) && ids.empty ());
	assert (Dubbing::filter ("^Ника \\[1\\]\\+$", rows, ids, message) && ids.size () == groups * 2);
	assert (!Dubbing::filter ("[", rows, ids, message) && !message.empty () && ids.size () == groups * 2);
	Dubbing::CueBook book (rows);
	book.reset (ids);
	book.search ("", "");
	assert (book.active (9) == SIZE_MAX);
	assert (book.active (1100000) == SIZE_MAX);
	constexpr int64_t offset = -5;
	constexpr int64_t lead = 1750;
	for (size_t g = 0; g < groups; ++g) {
		const auto id = 4 * g;
		const int64_t start = 10 + 40 * g;
		assert (ids[2 * g] == id && ids[2 * g + 1] == id + 1);
		assert (rows[id].text == "Да, тут\nещё" && rows[id].actor == role);
		assert (book.active (start) == id + 1 && book.active (start + 9) == id + 1);
		assert (book.active (start + 10) == id && book.active (start + 20) == 0);
		const auto span = Dubbing::span (rows[id], offset, lead);
		assert (span.start == start + offset && span.locate == std::max<int64_t> (0, start + offset - lead));
		Dubbing::Cursor cursor;
		cursor.index = id;
		assert (cursor.choose (rows, ids, 1, span.locate, offset, lead, 500) == id + 1);
		cursor.index = id + 1;
		assert (cursor.choose (rows, ids, -1, span.locate, offset, lead, 500) == id);
		assert (cursor.choose (rows, ids, 3, 1100000, offset, lead, 500) == id + 1);
		assert (book.hold_focus (cursor, span.locate, offset, lead, 500));
	}
	book.search ("ТУТ", "ника [1]+");
	while (book.pending ()) {
		book.scan (127);
	}
	assert (book.ids () == ids);
	assert (book.source (book.pages () - 1, Dubbing::CueBook::page_size - 1) == count - 3);
	std::printf ("PASS %zu ASS, %zu role hits, %zu active boundaries, %zu cursor steps\n",
	             rows.size (), ids.size (), groups * 4 + 2, groups * 3);
}
