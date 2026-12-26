// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once

#include <string>

namespace Gtk { class Window; }

namespace DAWLab {

// GTK thread. Pass two empty strings for the saved global settings.
void show_scan_windows (Gtk::Window& parent, std::string const& format, std::string const& id);

// Exact target of one confirmed installer. Never persist these overrides
// as plugin preferences. All four paths are absolute, including defaults.
struct InstalledWindowsProfile {
	std::string root, data, wine, prefix;
};

// Present the same dialog with a fixed target. No discovery on open.
void show_installed_windows (Gtk::Window& parent, InstalledWindowsProfile const& installed);

// Separate process only. Does not change the remembered startup revision.
void show_pair_windows (Gtk::Window& parent);

} // namespace DAWLab
