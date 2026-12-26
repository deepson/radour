// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once
#include <cstdint>
#include "ardour/libardour_visibility.h"

namespace ARDOUR {
class AudioEngine;
// One-shot cold export using the private Dummy process. After Ardour's
// cache warmup, let exactly this many idle cycles reach the graph, then
// keep the backend running without advancing processors until freewheel.
// Call before starting the engine, never on a live or shared backend.
LIBARDOUR_API bool prepare_cold_export (AudioEngine&, uint32_t idle_cycles);
// Process thread only, internal to libardour.
bool cold_export_waiting ();
}
