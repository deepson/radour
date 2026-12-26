// SPDX-License-Identifier: GPL-2.0-or-later
#pragma once
#include <string>
#include <glibmm/miscutils.h>
#include <lilv/lilv.h>

namespace DAWLab {
#if defined(__linux__) && defined(LILV_OPTION_LV2_PATH)
/* A relative search directory is valid for opendir but not a file URI.
 * Lilv can pass a null node to the bundle loader in that case. Resolve
 * only the relative entries for this world. Do not mutate the process
 * environment or turn an empty entry into a scan of the current directory. */
inline void
resolve_lv2_path (LilvWorld* world)
{
	const std::string path = Glib::getenv ("LV2_PATH");
	if (path.empty ()) {
		return;
	}
	std::string absolute;
	for (size_t pos = 0; pos < path.size ();) {
		const size_t end = path.find (':', pos);
		std::string dir = path.substr (pos, end - pos);
		pos = (end == std::string::npos) ? path.size () : end + 1;
		if (dir.empty ()) {
			continue;
		}
		for (const char* prefix : {"~", "$HOME", "${HOME}"}) {
			const auto len = std::char_traits<char>::length (prefix);
			if (dir.compare (0, len, prefix) == 0 && (dir.size () == len || dir[len] == '/')) {
				dir.replace (0, len, Glib::get_home_dir ());
				break;
			}
		}
		if (!Glib::path_is_absolute (dir)) {
			const std::string cwd = Glib::get_current_dir ();
			if (!Glib::path_is_absolute (cwd) || cwd.find (':') != std::string::npos) {
				continue;
			}
			dir = Glib::build_filename (cwd, dir);
		}
		if (dir.find (':') == std::string::npos) {
			if (!absolute.empty ()) {
				absolute += ':';
			}
			absolute += dir;
		}
	}
	if (absolute != path) {
		LilvNode* node = lilv_new_string (world, absolute.c_str ());
		lilv_world_set_option (world, LILV_OPTION_LV2_PATH, node);
		lilv_node_free (node);
	}
}
#endif
} // namespace DAWLab
