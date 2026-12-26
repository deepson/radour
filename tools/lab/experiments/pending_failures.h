// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once

#include <fstream>
#include <stdexcept>
#include <string>

// This process only runs against the generated throwaway session. Force real
// open and rename failures with directories in the temporary session root.
static void
verify_failures (ARDOUR::Session& s)
{
	auto read_file = [] (const char* path) {
		std::ifstream f (path, std::ios::binary);
		return std::string (std::istreambuf_iterator<char> (f), {});
	};
	if (s.save_state ("Base", true) != 0) {
		throw std::runtime_error ("Failed to seed recovery state");
	}
	const auto pending = read_file ("Base/Base.pending");
	const auto snapshot = read_file ("Base/Base.ardour");
	std::ofstream ("Base/Base.reclog") << "sentinel";
	if (pending.empty () || snapshot.empty () || g_mkdir ("Base/Base.tmp", 0700) ||
	    s.save_state ("Base", true) != -1 || read_file ("Base/Base.pending") != pending ||
	    read_file ("Base/Base.reclog") != "sentinel" || read_file ("Base/Base.ardour") != snapshot) {
		throw std::runtime_error ("Open failure did not preserve recovery state");
	}
	if (g_rename ("Base/Base.pending", "Base/previous.pending") ||
	    g_mkdir ("Base/Base.pending", 0700) || s.save_state ("Base", true) != -1 ||
	    g_file_test ("Base/Base.tmp", G_FILE_TEST_EXISTS) || read_file ("Base/Base.reclog") != "sentinel" ||
	    read_file ("Base/Base.ardour") != snapshot) {
		throw std::runtime_error ("Rename failure did not preserve recovery state");
	}
	std::cout << "PASS save failures" << std::endl;
}
