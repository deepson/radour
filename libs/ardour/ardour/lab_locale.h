// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once

#include <string>

#if defined(__linux__) && ENABLE_NLS
#include <clocale>
#include <glib.h>
#endif

namespace DAWLab {

// Call once at CLI startup, before ARDOUR::init starts any workers.
// The GUI handles its own translation preferences and YTK environment.
inline std::string
init_cli_locale (const char* configured)
{
#if defined(__linux__) && ENABLE_NLS
	const char* dir = g_getenv ("DAWLAB_LOCALEDIR");
	if (dir && g_path_is_absolute (dir) && g_file_test (dir, G_FILE_TEST_IS_DIR)) {
		const std::string path (dir);
		// gettext otherwise stays in "C". Keep numeric I/O and parsing unchanged.
		std::setlocale (LC_MESSAGES, "");
		return path;
	}
#endif
	return configured;
}

} // namespace DAWLab
