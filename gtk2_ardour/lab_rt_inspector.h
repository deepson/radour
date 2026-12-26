// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once

namespace Gtk { class Window; }

namespace DAWLab {

// Modal snapshot on the GTK control thread only. Zero denotes missing engine data.
void show_rt_inspector (Gtk::Window& parent, double sample_rate = 0, unsigned block_size = 0);

} // namespace DAWLab
