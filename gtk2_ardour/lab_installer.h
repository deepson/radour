// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once

#include <string>

namespace Gtk { class Window; }

namespace DAWLab {

// GTK thread only. Empty format and id use the saved global defaults.
void show_installer (Gtk::Window& parent, const std::string& format, const std::string& id);

} // namespace DAWLab
