// SPDX-License-Identifier: GPL-2.0-or-later
#pragma once

#include <array>
#include <optional>
#include <string>

#include "ardour/libardour_visibility.h"

class XMLNode;

namespace ARDOUR {
class AutomationList;
class Region;

namespace PendingXML {

// A single AudioRegion's final four children. Own every dynamic field, even
// when curve text repeats. No XML fragments, borrowed nodes or cached IDs.
struct LIBARDOUR_LOCAL Fade {
	struct Property {
		std::string name;
		std::string value;
	};
	std::array<Property, 5> properties;
	std::string events;
};

LIBARDOUR_LOCAL inline constexpr char const* list_tag   = "AutomationList";
LIBARDOUR_LOCAL inline constexpr char const* events_tag = "events";
LIBARDOUR_LOCAL inline constexpr std::array<char const*, 4> fade_tags { "FadeIn", "InverseFadeIn", "FadeOut", "InverseFadeOut" };
using Fades = std::array<Fade, fade_tags.size ()>;

LIBARDOUR_LOCAL bool capture_fade (AutomationList const&, Fade&);
LIBARDOUR_LOCAL XMLNode& region_state (Region&, std::optional<Fades>&);

// Keep the standalone PBD writer usable with arbitrary region-like objects.
template <typename Other>
XMLNode& region_state (Other& region, std::optional<Fades>&)
{
	return region.get_state ();
}

} // namespace PendingXML
} // namespace ARDOUR
