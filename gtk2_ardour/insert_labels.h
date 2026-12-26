// SPDX-License-Identifier: GPL-2.0-or-later
#pragma once

#include <memory>
#include <string>
#include <vector>

#include <glibmm/ustring.h>
#include <sigc++/signal.h>
#include "ardour/plugin_insert.h"
#include "ardour/route.h"
#include "ardour/session.h"

namespace Inserts {

using ARDOUR::PluginInsert;
using ARDOUR::Route;
using ARDOUR::Session;

struct Label {
	std::string text;
	std::string purpose;

	bool operator== (Label const& other) const {
		return text == other.text && purpose == other.purpose;
	}
};

inline Label
read (PluginInsert& pi)
{
	Label label;
	if (auto* node = pi.extra_xml ("MixerLabel")) {
		node->get_property ("text", label.text);
		node->get_property ("purpose", label.purpose);
	}
	return label;
}

inline std::string
clean (Glib::ustring const& input)
{
	Glib::ustring result;
	bool space = false;
	for (gunichar c : input) {
		if (g_unichar_isspace (c)) {
			space = !result.empty ();
		} else if (!g_unichar_iscntrl (c) && c != 0xfffe && c != 0xffff) {
			if (space) {
				result += ' ';
				space = false;
			}
			result += c;
		}
	}
	return result.raw ();
}

/* Positions count visible plug-ins, including instruments, across the fader.
 * They are only for display. Never persist them or resolve a command by slot. */
inline unsigned
number (Route const& route, PluginInsert const& pi)
{
	unsigned n = 0, result = 0;
	route.foreach_processor ([&] (std::weak_ptr<ARDOUR::Processor> p) {
		auto plugin = std::dynamic_pointer_cast<PluginInsert> (p.lock ());
		if (plugin && plugin->display_to_user ()) {
			++n;
			if (plugin.get () == &pi) {
				result = n;
			}
		}
	});
	return result;
}

inline bool
owns_control (Route const& route, ARDOUR::Processor& processor, std::shared_ptr<ARDOUR::AutomationControl> const& ac)
{
	return ac && route.processor_by_id (processor.id ()).get () == &processor &&
	       processor.control (ac->parameter (), false) == ac;
}

/* The editor can temporarily show multiple visually linked controls.
 * Remove only the pinned control from the next auto-hide, by identity. */
inline bool
forget_temporary (ARDOUR::WeakAutomationControlList& temporary, std::shared_ptr<ARDOUR::AutomationControl> const& ac)
{
	bool found = false;
	temporary.remove_if ([&] (std::weak_ptr<ARDOUR::AutomationControl> const& weak) {
		auto c = weak.lock ();
		if (c && c == ac) {
			found = true;
		}
		return !c || c == ac;
	});
	return found;
}

inline std::string
original (PluginInsert& pi)
{
	std::string const plugin = pi.plugin ()->name ();
	return pi.name () == plugin ? plugin : pi.name () + " (" + plugin + ")";
}

inline std::string
short_text (std::string const& text, size_t limit)
{
	Glib::ustring const utf8 (text);
	return utf8.size () > limit ? utf8.substr (0, limit).raw () + "…" : text;
}

inline std::string
title (PluginInsert& pi, unsigned n, bool compact = false)
{
	auto const label = read (pi);
	auto field = [compact] (std::string const& s) { return compact ? short_text (s, 16) : s; };
	std::string result = n ? std::to_string (n) + " · " : "";
	if (!label.text.empty ()) {
		result += field (label.text) + " — ";
	}
	if (!label.purpose.empty ()) {
		result += "«" + field (label.purpose) + "» · ";
	}
	return result + field (original (pi));
}

struct Edit {
	std::weak_ptr<PluginInsert> target;
	Label before;
	Label after;

	Edit (std::shared_ptr<PluginInsert> const& pi, Label const& from, Label const& to)
		: target (pi), before (from), after (to) {}
};

extern sigc::signal<void, PluginInsert const*> changed;

enum Result { Applied, Unchanged, Saving, Stale };

inline Result
apply (Route& route, std::vector<Edit> const& edits)
{
	auto& session = route.session ();
	Session::StateProtector guard (&session);
	if (guard.save_in_progress ()) {
		return Saving;
	}
	if (!session.writable () || session.deletion_in_progress () || session.route_by_id (route.id ()).get () != &route) {
		return Stale;
	}

	/* A modal dialog runs a nested main loop. Validate the entire selection
	 * again before changing any Extra node, even if a removed insert lives on. */
	std::vector<std::shared_ptr<PluginInsert>> targets;
	for (auto const& edit : edits) {
		auto pi = edit.target.lock ();
		if (!pi || route.processor_by_id (pi->id ()) != pi || !(read (*pi) == edit.before)) {
			return Stale;
		}
		targets.push_back (pi);
	}
	bool dirty = false;
	for (size_t i = 0; i < edits.size (); ++i) {
		auto const& edit = edits[i];
		if (edit.before == edit.after) {
			continue;
		}
		auto* node = targets[i]->extra_xml ("MixerLabel", true);
		auto set = [node] (char const* key, std::string const& value) {
			if (value.empty ()) {
				node->remove_property (key);
			} else {
				node->set_property (key, value);
			}
		};
		set ("text", edit.after.text);
		set ("purpose", edit.after.purpose);
		dirty = true;
	}
	if (!dirty) {
		return Unchanged;
	}
	session.set_dirty ();
	for (size_t i = 0; i < edits.size (); ++i) {
		if (!(edits[i].before == edits[i].after)) {
			changed (targets[i].get ());
		}
	}
	return Applied;
}

/* Dropping settings onto an existing insert is different from cloning it.
 * Retain the recipient's identity, including an intentionally empty label. */
inline void
preserve_destination (XMLNode& state, PluginInsert& destination)
{
	state.set_property ("name", destination.name ());
	auto* extra = state.child ("Extra");
	if (extra) {
		extra->remove_nodes_and_delete ("MixerLabel");
	}
	if (auto* node = destination.extra_xml ("MixerLabel")) {
		if (!extra) {
			extra = state.add_child ("Extra");
		}
		extra->add_child_copy (*node);
	}
}

} // namespace Inserts
