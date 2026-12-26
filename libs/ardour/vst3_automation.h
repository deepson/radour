// SPDX-License-Identifier: GPL-2.0-or-later
#pragma once

#include <memory>
#include <vector>

namespace ARDOUR {
class Plugin;

/* Bounce can run outside the backend's process thread. Only the thread
 * currently rendering these instances owns their parameter lists. */
class VST3AutomationBlock {
public:
	using Instances = std::vector<std::shared_ptr<Plugin>>;

	explicit VST3AutomationBlock (Instances const* instances);
	~VST3AutomationBlock ();
	VST3AutomationBlock (VST3AutomationBlock const&) = delete;
	VST3AutomationBlock& operator= (VST3AutomationBlock const&) = delete;

	static bool owns (Plugin const*);

private:
	Instances const* _instances;
	Instances const* _previous;
};
} // namespace ARDOUR
