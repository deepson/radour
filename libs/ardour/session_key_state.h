// SPDX-License-Identifier: GPL-2.0-or-later
#pragma once
#include <ardour/scale.h>
#include <ardour/session.h>

namespace DAWLab {
/* ROLL-09. Only accept twelve-tone pitch classes from libardour's own
 * registry. Neither the order of the menu nor the translated name
 * identifies a mode across locales. The lower twelve bits of ring_id()
 * describe semitone positions relative to the tonic. */
inline ARDOUR::MusicalMode const*
mode_for_mask (int mask)
{
	if (mask < 1 || mask > 4095 || !(mask & 1)) {
		return nullptr;
	}
	auto const& modes = ARDOUR::MusicalMode::modes_by_id;
	auto it = modes.find ((12 << 16) | mask);
	if (it == modes.end () || it->second.tuning () != ARDOUR::TwelveTone || it->second.type () != ARDOUR::PitchClass) {
		return nullptr;
	}
	return &it->second;
}

inline void
save_session_key (ARDOUR::Session& s)
{
	auto const* k = s.key ();
	if (!k || k->tuning () != ARDOUR::TwelveTone || !mode_for_mask (k->ring_id () & 4095)) {
		return;
	}
	auto* node = s.extra_xml ("DAWLabSessionKey", true);
	node->set_property ("root", int (k->root ()));
	node->set_property ("intervals", k->ring_id () & 4095);
	s.set_dirty ();
}

inline void
load_session_key (ARDOUR::Session& s)
{
	int root = 0;
	int mask = 0;
	auto const* node = s.extra_xml ("DAWLabSessionKey");
	if (!node || !node->get_property ("root", root) || !node->get_property ("intervals", mask) || root < 0 || root > 11) {
		return;
	}
	auto const* mode = mode_for_mask (mask);
	auto const* k = s.key ();
	if (mode && (!k || k->root () != root || k->ring_id () != mode->ring_id ())) {
		s.set_key (new ARDOUR::MusicalKey (root, *mode));
	}
}
} // namespace DAWLab
