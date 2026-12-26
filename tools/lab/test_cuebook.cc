// SPDX-License-Identifier: GPL-3.0-or-later
#include <cassert>
#include <iostream>
#include <numeric>
#include <random>
#include "dub_cuebook.h"
#include "dub_navigation.h"
#include "dub_draft.h"

using namespace Dubbing;

static void
overlaps ()
{
	std::vector<Cue> rows {{0, 1000, "Ника", "За кадром"}, {20, 200, "Ян", "Нет"},
	                       {20, 50, "НИКА", "Ёж [1]"}, {50, 80, "Ян", "да"}, {400, 500, "", "Straße"}};
	CueBook book (rows);
	book.reset ({0, 1, 2, 3, 4});
	book.search ("", "");
	assert (book.active (-1) == SIZE_MAX);
	assert (book.active (0) == 0);
	assert (book.active (20) == 2);
	assert (book.active (50) == 3);
	assert (book.active (80) == 1);
	assert (book.active (200) == 0);
	assert (book.active (1000) == SIZE_MAX);
	book.search (" ёж [1] ", "ник");
	book.scan (3);
	assert (book.pending () && book.source (0, 0) == SIZE_MAX && book.active (30) == SIZE_MAX);
	book.scan (5);
	assert (book.ids () == CueBook::Indices {2});
	assert (book.active (49) == 2 && book.active (50) == SIZE_MAX);
	book.search ("STRASSE", "");
	book.scan (5);
	assert (book.ids () == CueBook::Indices {4});
	book.search ("нет", "ника");
	book.scan (5);
	assert (book.ids ().empty () && !book.pages ());
	book.search ("", "НИ");
	book.scan (5);
	assert (book.active (50) == 0);
	assert (book.position (1) == SIZE_MAX && book.position (2) == 1);
	assert (book.source (0, 1) == 2 && book.source (0, 2) == SIZE_MAX);
	Cursor c {0, 0, 5};
	assert (c.choose (rows, book.ids (), 1, 0, 0, 2000, 1000) == 2);
	auto line = span (rows[book.source (0, 1)], -10, 2000);
	assert (line.locate == 0 && line.start == 10 && line.end == 40);

	// Compare with a full scan in both time directions and across gaps.
	std::mt19937 rng (42);
	rows.clear ();
	CueBook::Indices scope;
	for (int64_t i = 0; i < 2000; ++i) {
		const int64_t start = (i / 4) * 10;
		rows.push_back ({start, start + 1 + int64_t (rng () % 60), "", ""});
		if (rng () % 3) {
			scope.push_back (i);
		}
	}
	book.reset (scope);
	book.search ("", "");
	for (int n = 0; n < 3000; ++n) {
		const int64_t pos = int64_t (rng () % 5200) - 60;
		size_t expected = SIZE_MAX;
		for (size_t i : scope) {
			if (rows[i].start_ms <= pos && rows[i].end_ms > pos) {
				expected = i;
			}
		}
		assert (book.active (pos) == expected);
	}
}

static void
series ()
{
	std::vector<Cue> rows;
	CueBook::Indices all (100000);
	std::iota (all.begin (), all.end (), 0);
	for (int64_t i = 0; i < 100000; ++i) {
		rows.push_back ({i * 100, i == 0 ? 11000000 : i * 100 + 50,
		                 i % 2 ? "Голос" : "Шум", i % 3 ? "Нет" : "Да"});
	}
	CueBook book (rows);
	book.reset (all);
	book.search ("", "");
	assert (!book.pending () && book.pages () == 500);
	assert (book.active (9999950) == 0 && book.active (9999949) == 99999);
	assert (book.source (499, 199) == 99999 && book.source (500, 0) == SIZE_MAX);
	assert (book.source (SIZE_MAX, 0) == SIZE_MAX && book.source (0, 200) == SIZE_MAX);
	book.search ("нет", "");
	book.scan (1000);
	assert (book.pending ());
	book.search ("да", "ОЛО");
	while (book.pending ()) {
		book.scan (777);
	}
	assert (book.ids ().size () == 16667 && book.pages () == 84);
	for (size_t i = 0; i < book.ids ().size (); ++i) {
		const size_t id = 6 * i + 3;
		assert (book.source (i / 200, i % 200) == id && book.position (id) == i);
	}
	assert (book.source (83, 67) == SIZE_MAX && book.active (9999950) == SIZE_MAX);
	Cursor cursor {book.source (0, 199), 0, 10};
	const size_t target = cursor.choose (rows, book.ids (), 1, 0, 500, 2000, 100);
	assert (target == book.source (1, 0));
	assert (book.adjacent (cursor.index, 1) == target);
	assert (book.adjacent (target, -1) == cursor.index);
	assert (book.adjacent (book.ids ().front (), -1) == SIZE_MAX);
	assert (book.adjacent (book.ids ().back (), 1) == SIZE_MAX);
	assert (book.adjacent (2, 1) == SIZE_MAX);
	auto line = span (rows[target], 500, 2000);
	assert (line.locate == 118800 && line.start == 120800 && line.end == 120850);
	Cursor focus {target, 200000, 10};
	assert (book.hold_focus (focus, 200000, 500, 2000, 100));
	assert (!book.hold_focus (focus, 200000, 500, 2000, 260));
	assert (book.hold_focus (focus, 118800, 500, 2000, 5000));
	assert (!book.hold_focus (focus, 120800, 500, 2000, 5000));
	focus.range_only = true;
	assert (book.hold_focus (focus, 199999, 500, 2000, 5000));
	assert (!book.hold_focus (focus, 118800, 500, 2000, 5000));
	book.search ("", "шум");
	book.scan (1234);
	rows = {{0, 1, "Другой", "Да"}};
	book.reset ({0, 0, 1, SIZE_MAX});
	book.search ("да", "другой");
	book.scan (1);
	assert (book.ids () == CueBook::Indices {0} && book.active (0) == 0);
}

static void
keyboard ()
{
	using Move = CueBook::Move;
	std::vector<Cue> rows;
	CueBook::Indices all;
	for (int64_t i = 0; i < 406; ++i) {
		all.push_back (i);
		rows.push_back ({i, i + 1, i % 2 ? "Голос" : "Шум", ""});
	}
	CueBook book (rows);
	book.reset (all);
	book.search ("", "голос");
	book.scan (100);
	assert (book.pending () && book.moved (1, Move::Last) == SIZE_MAX);
	book.scan (all.size ());
	assert (book.pages () == 2 && book.ids ().size () == 203);
	assert (book.moved (399, Move::Down) == 401);
	assert (book.moved (401, Move::Up) == 399);
	assert (book.moved (3, Move::PageDown) == 403);
	assert (book.moved (403, Move::PageUp) == 3);
	assert (book.moved (399, Move::PageDown) == 405);
	assert (book.moved (3, Move::PageUp) == 1);
	assert (book.moved (401, Move::Last) == 405);
	assert (book.moved (403, Move::First) == 1);
	assert (book.moved (1, Move::Up) == 1 && book.moved (405, Move::Down) == 405);
	assert (book.moved (2, Move::Down) == SIZE_MAX);
	book.reset ({});
	book.search ("", "");
	assert (book.moved (1, Move::First) == SIZE_MAX);
}

static void
drafts ()
{
	DubSettings original;
	original.path = "old.ass";
	DubDraft draft {original, original, "2,", ""};
	draft.value.pattern = "^Го";
	draft.value.lane = true;
	// Inherited changes or undo should not restore the old file or
	// suppress incoming changes to untouched fields.
	DubSettings incoming;
	incoming.path = "new.srt";
	incoming.auto_match = false;
	incoming.visible = false;
	incoming.preroll_ms = 3500;
	auto result = draft.restore (incoming);
	assert (result.path == "new.srt" && result.pattern == "^Го");
	assert (!result.auto_match && !result.visible && result.lane);
	assert (result.preroll_ms == 3500 && draft.preroll_text == "2,");
	assert (draft.offset_text && draft.offset_text->empty ());
	draft.value.path = "picked.ass";
	result = draft.restore (incoming);
	assert (result.path == "picked.ass" && !result.reload);
}

int main ()
{
	drafts ();
	overlaps ();
	series ();
	keyboard ();
	std::cout << "PASS cuebook: drafts, overlaps, search, cancellation, keyboard paging, 100000 rows\n";
}
