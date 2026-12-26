// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once

#include <string>

namespace Gtk { class Window; }

namespace DAWLab {

// Read engine state only on demand, when opening the inspector.
void show_current_rt_inspector (Gtk::Window& parent);

// Empty format AND id edit the defaults. Otherwise pass the exact policy key.
void show_plugin_dialog (Gtk::Window& parent, const std::string& format, const std::string& id, const std::string& label);

} // namespace DAWLab
