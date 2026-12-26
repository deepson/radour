// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once

#include "ardour/libardour_visibility.h"
#include <map>
#include <optional>
#include <string>
#include <utility>

// Xlib defines Status as a macro. Preserve the caller's macro and provide
// Result as an equivalent spelling for clients using Xlib.
#pragma push_macro("Status")
#undef Status

namespace DAWLab {

/* Linux, C++17 + glib-2.0. No GTK, Ardour, process launch or plugin scanning.
 * Use on the control thread. Call load() before editing. Missing file is OK.
 * After Conflict reload and show the user the current values before retrying. */
class LIBARDOUR_API PluginPolicy
{
public:
	enum class Host { Auto, InProcess, Bridge };
	enum class Status {
		Ok, NotLoaded, InvalidKey, InvalidHost, InvalidWine, InvalidPrefix,
		InvalidProfile, InvalidFile, UnsupportedVersion, LimitExceeded,
		Conflict, Busy, IoError, DurabilityUnknown, BridgeUnavailable,
		WineUnavailable, PrefixUnavailable
	};

	using Result = Status;

	// Exact format names as in ARDOUR::PluginType. Also Windows_VST3 and CLAP.
	using Key = std::pair<std::string, std::string>; // format, unique ID (UTF-8)

	struct Settings {
		Host        host = Host::Auto;
		std::string wine;   // empty = bundled Wine
		std::string prefix; // empty = managed dedicated prefix
		bool        dxvk = false;
		bool        vkd3d = false;
	};

	// nullopt inherits that field. Explicit empty strings and false override it.
	struct Override {
		std::optional<Host>        host;
		std::optional<std::string> wine;
		std::optional<std::string> prefix;
		std::optional<bool>        dxvk;
		std::optional<bool>        vkd3d;
	};

	// Supplied by the launcher for this plugin and effective settings.
	struct Runtime {
		bool bridge_available = false;
		bool wine_available   = false;
		bool prefix_available = false;
		bool windows          = false; // also set for Windows binaries tagged VST3
	};

	struct Decision {
		Status   status = Status::NotLoaded;
		Host     host = Host::Auto; // resolved target, even on a bridge refusal
		Settings settings;          // inherited request, before mandatory isolation
		bool     windows = false;
		bool     allowed () const { return status == Status::Ok; }
	};

	// Uses only $XDG_CONFIG_HOME/dawlab9 or $HOME/.config/dawlab9.
	PluginPolicy ();
	Status load ();
	Status save ();
	std::string const& path () const { return _path; }
	std::string const& revision () const { return _revision; }

	Settings const& defaults () const { return _defaults; }
	std::map<Key, Override> const& overrides () const { return _overrides; }
	Override get_override (Key const&) const;
	Settings effective (Key const&) const;
	Status set_defaults (Settings const&);
	Status set_override (Key const&, Override const&); // empty = remove
	Status reset_override (Key const&);
	Status reset_defaults (); // keeps overrides
	Status reset_all ();

	// Launch only when allowed(). Never fall back after a bridge error.
	Decision resolve (Key const&, Runtime const&) const;
	static Status validate (Key const&);
	static Status validate (Settings const&);
	static char const* name (Host);
	static char const* name (Status);
	static std::optional<Host> parse_host (std::string const&);

private:
	std::string _path;
	std::string _revision;
	Settings _defaults;
	std::map<Key, Override> _overrides;
	Status _state = Status::NotLoaded;
};

} // namespace DAWLab

#pragma pop_macro("Status")
