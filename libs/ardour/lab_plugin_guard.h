// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once

#include "ardour/plugin_types.h"
#include "lab_plugin_policy.h"

namespace ARDOUR {
class PluginInfo;
}

namespace DAWLab {

// Linux insert creation only. Never call this from DSP, scanning or the GUI's
// render loop. The early process-thread check is a backstop, not a scheduler.
class PluginGuard
{
public:
	enum class Reason {
		OutsideScope, StandardLoader, Yabridge, NativeBridgeUnavailable, PolicyError, ProcessThread
	};

	struct Decision {
		Reason reason;
		PluginPolicy::Result status;
		bool allowed () const noexcept
		{
			return reason == Reason::OutsideScope || reason == Reason::StandardLoader || reason == Reason::Yabridge;
		}
	};

	// Optional scope for PlugInsertBase::find_and_load_plugin. Check denied()
	// after each lookup, before legacy VST substitution or a "missing" log.
	class Lookup {
	public:
		Lookup () noexcept;
		~Lookup ();
		Lookup (Lookup const&) = delete;
		Lookup& operator= (Lookup const&) = delete;
		bool denied () const noexcept { return _denied; }

	private:
		friend class PluginGuard;
		Lookup* _previous;
		bool _denied = false;
	};

	// First statement of the four Linux PluginInfo::load implementations:
	// if (!DAWLab::PluginGuard::allow (*this)) return ARDOUR::PluginPtr ();
	static bool allow (ARDOUR::PluginInfo const&);

	// module is PluginInfo::path, not the VST3 bundle directory.
	static Decision check (bool process_thread, ARDOUR::PluginType, std::string const& unique_id,
	                       std::string const& module, bool internal = false);
};

} // namespace DAWLab
