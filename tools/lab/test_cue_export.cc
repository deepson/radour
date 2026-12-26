// SPDX-License-Identifier: GPL-3.0-or-later
#include <cassert>
#include <csignal>
#include <fstream>
#include <iostream>
#include <numeric>
#include <sys/resource.h>

#include "dub_cuebook.h"
#include "dub_export.h"

using namespace Dubbing;
using namespace Dubbing::Export;

static std::string
read_file (const fs::path& path)
{
	std::ifstream f (path, std::ios::binary);
	assert (f);
	return std::string (std::istreambuf_iterator<char> (f), {});
}

int main (int argc, char** argv)
{
	assert (argc == 2);
	const auto dir = fs::absolute (argv[1]) / "results";
	assert (fs::create_directory (dir));
	const auto source = (dir / "оригинал.srt").string ();
	const auto csv = (dir / "лист.csv").string ();
	const auto srt = (dir / "копия.SRT").string ();
	const auto session = (dir / "тест.ardour").string ();
	std::ofstream (source) << "original";
	std::ofstream (session) << "session";
	Destination target;
	assert (!inspect (source, source, target).empty ());
	assert (!inspect (session, source, target).empty ());
	assert (!inspect ("file.csv", source, target).empty ());
	assert (!inspect (csv, csv, target).empty ()); // missing source
	fs::create_symlink ("лист.csv", dir / "dangling.srt");
	assert (!inspect (csv, (dir / "dangling.srt").string (), target).empty ());
	fs::create_directory_symlink (dir, dir / "alias");
	assert (!inspect ((dir / "alias" / "оригинал.srt").string (), source, target).empty ());
	fs::create_symlink (source, dir / "link.srt");
	assert (!inspect ((dir / "link.srt").string (), source, target).empty ());
	assert (!inspect (source, (dir / "link.srt").string (), target).empty ());
	fs::create_hard_link (source, dir / "hard.csv");
	assert (!inspect ((dir / "hard.csv").string (), source, target).empty ());
	fs::create_directory (dir / "folder.srt");
	assert (!inspect ((dir / "folder.srt").string (), source, target).empty ());

	const std::vector<Cue> rows {
		{0, 100, "", "до нуля"},
		{100, 800, " =1+1", "Привет, \"Ян\"!\nЕщё\n\n& <b>текст</b>\n00:00:00,000 --> 00:00:10,000"},
		{100, 900, "Ян", "=1+2"},
		{2200, 4200, "Роль\t1", "-2 + 3"},
	};
	const CueBook::Indices all {0, 1, 2, 3};
	auto run = [&] (bool confirmed, const CueBook::Indices& ids, const std::function<bool ()>& allowed) {
		return save (target, confirmed, source, rows, ids, -150, 2000, allowed);
	};
	const auto yes = [] { return true; };
	assert (inspect (csv, source, target).empty ());
	assert (!run (true, {}, yes).error.empty ());
	assert (!run (false, all, [] { return false; }).error.empty ());
	assert (!run (false, {0}, yes).error.empty ());
	assert (!run (false, {1, 2, 4}, yes).error.empty ());
	assert (!run (false, {1, 1}, yes).error.empty ());
	assert (!fs::exists (csv));
	assert (run (false, all, yes).count == 3);
	auto original = read_file (csv);
	assert (!run (false, all, yes).error.empty ()); // stale non-existing target
	assert (inspect (csv, source, target).empty () && target.exists);
	assert (!run (false, all, yes).error.empty ());
	int checks = 0;
	assert (!run (true, all, [&] {
		assert (read_file (csv) == original);
		return ++checks < 3; // recording starts before commit
	}).error.empty ());
	assert (checks == 3 && read_file (csv) == original);
	assert (!run (true, {1, 2, 999}, yes).error.empty ());
	assert (read_file (csv) == original);
	std::ofstream (csv) << "concurrent change";
	assert (!run (true, all, yes).error.empty ());
	assert (read_file (csv) == "concurrent change");
	assert (inspect (csv, source, target).empty ());
	assert (run (true, all, yes).count == 3 && read_file (csv) == original);
	Destination fresh;
	const auto race = (dir / "race.csv").string ();
	assert (inspect (race, source, fresh).empty ());
	checks = 0;
	assert (!save (fresh, false, source, rows, all, 0, 0, [&] {
		if (++checks == 3) {
			std::ofstream (race) << "another writer";
		}
		return true;
	}).error.empty ());
	assert (read_file (race) == "another writer");

	for (const std::string value : {"=A1", "+1", "-1", "@test", " \t+1", "\n1", "　＝2", "﻿@3", "＋2", "－1", "＠я"}) {
		assert (field (value).substr (0, 2) == "\"'");
	}
	assert (inspect (srt, source, target).empty ());
	assert (run (false, all, yes).count == 3);
	const auto bytes = read_file (srt);
	assert (bytes.find ("1\r\n00:00:00,000 --> 00:00:00,650\r\n") == 0);
	std::vector<Cue> imported;
	std::string error;
	assert (parse (bytes, imported, error) && imported.size () == 3 && error.empty ());
	for (size_t i = 0; i < imported.size (); ++i) {
		assert (imported[i].text == rows[i + 1].text);
		assert (imported[i].start_ms == span (rows[i + 1], -150, 2000).start);
		assert (imported[i].end_ms == rows[i + 1].end_ms - 150);
	}
	assert (inspect (srt, source, target).empty ());
	assert (!save (target, true, source, rows, {1}, INT64_MAX, 0, yes).error.empty ());
	assert (!save (target, true, source, rows, {1}, 36000000000LL, 0, yes).error.empty ());
	assert (read_file (srt) == bytes);

	// Force a real buffered write error. Preserve the old destination.
	struct rlimit limit {};
	assert (getrlimit (RLIMIT_FSIZE, &limit) == 0);
	auto small = limit;
	small.rlim_cur = 10;
	std::signal (SIGXFSZ, SIG_IGN);
	assert (setrlimit (RLIMIT_FSIZE, &small) == 0);
	assert (!run (true, all, yes).error.empty ());
	assert (setrlimit (RLIMIT_FSIZE, &limit) == 0);
	assert (read_file (srt) == bytes);

	std::vector<Cue> series;
	CueBook::Indices ids (100000);
	std::iota (ids.begin (), ids.end (), 0);
	for (int64_t n = 0; n < 100000; ++n) {
		series.push_back ({n * 100, n * 100 + 50, n % 2 ? "Голос" : "Шум", "Текст " + std::to_string (n)});
	}
	CueBook book (series);
	book.reset (ids);
	book.search ("текст", "гол");
	book.scan (1000);
	assert (!book.ids ().empty () && !available (book, false, true, false));
	book.scan (100000);
	assert (book.pages () == 250 && available (book, false, true, false));
	assert (!available (book, true, true, false)); // debounce
	assert (!available (book, false, false, false)); // draft
	assert (!available (book, false, true, true)); // recording
	assert (save (target, true, source, series, book.ids (), 250, 2000, yes).count == 50000);
	assert (parse (read_file (srt), imported, error) && imported.size () == 50000 && error.empty ());
	for (size_t i = 0; i < imported.size (); ++i) {
		const auto& cue = series[2 * i + 1];
		assert (imported[i].start_ms == cue.start_ms + 250 && imported[i].end_ms == cue.end_ms + 250);
		assert (imported[i].text == cue.text);
	}
	const auto big = (dir / "series.csv").string ();
	assert (inspect (big, source, target).empty ());
	assert (save (target, false, source, series, book.ids (), 250, 2000, yes).count == 50000);
	assert (read_file (source) == "original" && read_file (session) == "session");
	for (const auto& entry : fs::directory_iterator (dir)) {
		assert (entry.path ().filename ().string ().find (".cuebook-") != 0);
	}
	std::cout << "PASS 250 pages, SRT via Rust, guard, overwrite, write failure, cleanup\n";
}
