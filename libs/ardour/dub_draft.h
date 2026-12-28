/* SPDX-License-Identifier: GPL-3.0-or-later */
#pragma once

#include <cstdint>
#include <string>
#include <optional>

struct DubSettings {
	std::string path;
	std::string pattern;
	bool        project    = false;
	int64_t     preroll_ms = 2000;
	int64_t     offset_ms  = 0;
	bool        lane       = false;
	bool        auto_match = true;
	bool        reload     = false; /* one-shot request, not persisted */
	bool        visible    = true;
};

/* Store only in the dialog, keyed by route ID (empty for project).
 * On undo or a change of inherited defaults, keep edited fields but
 * take the rest from the new baseline, including the embedded source. */
struct DubDraft {
	DubSettings base, value;
	std::optional<std::string> preroll_text, offset_text;

	DubSettings restore (DubSettings state) const
	{
		if (base.path != value.path) {
			state.path = value.path;
		}
		if (base.pattern != value.pattern) {
			state.pattern = value.pattern;
		}
		if (base.auto_match != value.auto_match) {
			state.auto_match = value.auto_match;
		}
		if (base.lane != value.lane) {
			state.lane = value.lane;
		}
		if (base.visible != value.visible) {
			state.visible = value.visible;
		}
		return state;
	}
};
