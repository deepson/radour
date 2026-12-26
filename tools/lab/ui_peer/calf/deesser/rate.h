// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once
#include <lv2/atom/atom.h>
#include <lv2/options/options.h>
#include <lv2/parameters/parameters.h>
#include <lv2/urid/urid.h>

// Resolve the actual sample rate in the host, never forward its pointers.
static unsigned sample_rate (const LV2_Feature* const* features) {
	const LV2_Options_Option* opt = nullptr;
	const LV2_URID_Map* map = nullptr;
	for (; *features; ++features) {
		if (!strcmp ((*features)->URI, LV2_OPTIONS__options))
			opt = static_cast<const LV2_Options_Option*> ((*features)->data);
		if (!strcmp ((*features)->URI, LV2_URID__map))
			map = static_cast<const LV2_URID_Map*> ((*features)->data);
	}
	if (!map || !map->map || !opt) return 0;
	auto key = map->map (map->handle, LV2_PARAMETERS__sampleRate);
	auto type = map->map (map->handle, LV2_ATOM__Float);
	for (; opt->key; ++opt) {
		if (opt->context != LV2_OPTIONS_INSTANCE || opt->key != key || opt->type != type ||
		    opt->size != sizeof (float) || !opt->value) continue;
		float rate;
		memcpy (&rate, opt->value, sizeof rate);
		if (rate >= 8000 && rate <= 768000) return std::lround (rate);
	}
	return 0;
}
