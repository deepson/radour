/* SPDX-License-Identifier: GPL-3.0-or-later */
#pragma once

#include <cmath>

#include "pbd/memento_command.h"
#include "ardour/gain_control.h"
#include "ardour/route.h"

namespace ARDOUR {

/* Playback writes into the same scalar as the manual fader. Restoring an
 * empty Off list after auditioning a phrase would leave the last automated
 * value in use. Restore only that scalar, after undoing the list. */
class DubGainUndo : public SimpleMementoCommandBinder<GainControl>
{
public:
	explicit DubGainUndo (Route& route)
		: SimpleMementoCommandBinder<GainControl> (*route.gain_control ())
		, _route (route.id ())
		, _gain (route.gain_control ())
	{}

	std::string type_name () const override { return "ARDOUR::DubGainUndo"; }
	void add_state (XMLNode* node) override { node->set_property ("obj-id", _route.to_s ()); }

	void set_state (XMLNode const& node, int) const override
	{
		auto gain = _gain.lock ();
		double value;
		if (gain && gain->automation_state () == Off && node.get_property ("value", value) &&
		    std::isfinite (value) && value >= gain->lower () && value <= gain->upper ()) {
			gain->set_value (value, PBD::Controllable::NoGroup);
		}
	}

private:
	PBD::ID                    _route;
	std::weak_ptr<GainControl> _gain;
};

} // namespace ARDOUR
