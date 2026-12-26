// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once

#include <string>

namespace Gtk { class Window; }

namespace DAWLab {

// Snapshot from the Windows scan dialog. Use effective absolute paths,
// including the resolved defaults. An absent format has an empty path.
struct ScanPaths {
	std::string root, prefix, wine, vst2, vst3;
};

// GTK thread, explicit user action only. Does not launch a scanner.
void show_scan_paths (Gtk::Window& parent, ScanPaths paths);

} // namespace DAWLab
