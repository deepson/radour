// SPDX-License-Identifier: GPL-3.0-or-later
// LXVST's module, dispatcher, audio and state code are provided by libardour.
// The headless host does not run GTK's external editor thread. Editor lifetime
// is owned by Surface on the same thread that instantiated the plugin.
#include "ardour/linux_vst_support.h"
int vstfx_init (void*) { return 0; }
void vstfx_exit () {}
void vstfx_destroy_editor (VSTState*) {}
