/* DAW Lab. SPDX-License-Identifier: GPL-3.0-or-later */
#include "ardour/subtitle_command.h"
#include "ardour/session.h"
#include "ardour/route.h"
#include "pbd/error.h"
#include <map>
#include <set>

using namespace ARDOUR;

namespace {
constexpr char root[] = "DAWLabSubtitles";
constexpr char action[] = "DAWLabSubtitleCommand";
constexpr size_t max_bytes = 32 * 1024 * 1024;
constexpr size_t block = 192 * 1024;
constexpr size_t max_encoded = (max_bytes + 2) / 3 * 4;

std::string
attribute (const XMLNode* xml, const char* key)
{
	std::string result;
	if (xml) {
		xml->get_property (key, result);
	}
	return result;
}

bool
valid (const XMLNode& xml, bool settings_only, bool check_payload = false)
{
	if (xml.name () != root || !xml.has_property_with_value ("version", "1")) {
		return false;
	}
	const bool source = !attribute (&xml, "source").empty ();
	size_t chunks = 0;
	size_t total = 0;
	size_t decoded = 0;
	std::set<std::string> ids;
	for (const auto* node : xml.children ()) {
		if (!source) {
			return false;
		}
		if (node->name () == "Track") {
			const auto id = attribute (node, "id");
			if (id.empty () || !node->children ().empty () || !ids.insert (id).second) {
				return false;
			}
		} else if (node->name () == "Chunk" && !settings_only) {
			if (node->children ().size () != 1 || !node->children ().front ()->is_content ()) {
				return false;
			}
			const auto& data = node->child_content ();
			const auto length = data.size ();
			if (!length || length % 4 || length > block / 3 * 4 || ++chunks > (max_bytes + block - 1) / block
			    || (total += length) > max_encoded) {
				return false;
			}
			// Validate full bodies on input, once. Metadata replay must stay cheap.
			if (check_payload) {
				const size_t padding = data.back () != '=' ? 0 : (data[length - 2] == '=' ? 2 : 1);
				decoded += length / 4 * 3 - padding;
				if (decoded > max_bytes || data.find_first_not_of ("ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/", 0) < length - padding) {
					return false;
				}
			}
		} else {
			return false;
		}
	}
	return source == (settings_only || chunks != 0);
}

using Attributes = std::map<std::string, std::string>;
using Settings = std::map<std::string, Attributes>;

Settings
settings (const XMLNode* xml)
{
	Settings result;
	if (!xml || !xml->property ("source")) {
		return result;
	}
	for (auto* property : xml->properties ()) {
		if (property->name () != "revision" && property->name () != "document-id") {
			result[""][property->name ()] = property->value ();
		}
	}
	for (auto* track : xml->children ("Track")) {
		auto& attrs = result[attribute (track, "id")];
		for (auto* property : track->properties ()) {
			attrs[property->name ()] = property->value ();
		}
	}
	return result;
}

bool
identical_bytes (const XMLNode* xml, const XMLNode& next)
{
	if (!xml) {
		return !next.child ("Chunk");
	}
	const auto& a = xml->children ("Chunk");
	const auto& b = next.children ("Chunk");
	if (a.size () != b.size ()) {
		return false;
	}
	for (size_t i = 0; i < a.size (); ++i) {
		if (a[i]->child_content () != b[i]->child_content ()) {
			return false;
		}
	}
	return true;
}

std::unique_ptr<XMLNode>
metadata (const XMLNode* xml)
{
	auto copy = std::make_unique<XMLNode> (root);
	if (xml) {
		for (auto* property : xml->properties ()) {
			copy->set_property (property->name ().c_str (), property->value ());
		}
		for (auto* track : xml->children ("Track")) {
			copy->add_child_copy (*track);
		}
	} else {
		copy->set_property ("version", 1);
	}
	return copy;
}

void
prune_tracks (Session& session, XMLNode& xml)
{
	if (!xml.child ("Track")) {
		return;
	}
	std::set<std::string> ids;
	auto routes = session.get_routes ();
	for (const auto& route : *routes) {
		ids.insert (route->id ().to_s ());
	}
	const auto tracks = xml.children ("Track");
	for (const auto* track : tracks) {
		auto id = attribute (track, "id");
		if (!ids.count (id)) {
			xml.remove_node_and_delete ("Track", "id", id);
		}
	}
}
} // namespace

SubtitleCommand::SubtitleCommand (Session& session, std::unique_ptr<XMLNode> other, bool settings_only, const std::string& expected)
	: _session (session)
	, _other (std::move (other))
	, _settings_only (settings_only)
	, _expected (expected)
{
}

bool
SubtitleCommand::prepare (Session& session, std::unique_ptr<XMLNode> next, bool settings_only, std::unique_ptr<SubtitleCommand>& prepared)
{
	prepared.reset ();
	// HistoryOwner would abort the outer edit on a nested begin.
	if (!next || session.deletion_in_progress () || !session.writable () || session.actively_recording ()
	    || session.current_reversible_command () || !valid (*next, settings_only, true)) {
		return false;
	}
	const auto* current = session.extra_xml (root);
	if ((current && !valid (*current, false)) || (settings_only && (!current || !current->child ("Chunk")))) {
		return false;
	}
	prune_tracks (session, *next);
	if (!settings_only && identical_bytes (current, *next)) {
		if (!next->child ("Chunk")) {
			return true; // already empty
		}
		next->remove_nodes_and_delete ("Chunk");
		settings_only = true;
	}
	if (settings_only && settings (current) == settings (next.get ())) {
		return true;
	}
	next->remove_property ("document-id");
	const auto revision = PBD::UUID ().to_s ();
	const auto doc = settings_only ? attribute (current, "document-id") : revision;
	if (!doc.empty ()) {
		next->set_property ("document-id", doc);
	}
	next->set_property ("revision", revision);
	prepared.reset (new SubtitleCommand (session, std::move (next), settings_only, attribute (current, "revision")));
	return true;
}

bool
SubtitleCommand::commit (Session& session, std::unique_ptr<XMLNode> next, bool settings_only, const std::string& label)
{
	Session::StateProtector guard (&session);
	std::unique_ptr<SubtitleCommand> cmd;
	if (guard.save_in_progress () || !prepare (session, std::move (next), settings_only, cmd)) {
		return false;
	}
	if (!cmd) {
		return true;
	}
	session.begin_reversible_command (label);
	(*cmd) ();
	session.commit_reversible_command (cmd.release ());
	return true;
}

void
SubtitleCommand::operator() ()
{
	auto* current = _session.extra_xml (root);
	if ((current && !valid (*current, false)) || _expected != attribute (current, "revision")
	    || (_settings_only && (!current || !current->child ("Chunk")
	                            || attribute (current, "document-id") != attribute (_other.get (), "document-id")))) {
		PBD::warning << "DAW Lab: ignoring subtitle history for a different revision" << endmsg;
		return;
	}

	prune_tracks (_session, *_other);
	auto previous = metadata (current);
	if (current) {
		// Transfer ownership, never copy or re-encode subtitle bodies for filters.
		XMLNode& destination = _settings_only ? *_other : *previous;
		for (auto* chunk : current->children ("Chunk")) {
			destination.add_child_nocopy (*chunk);
		}
		current->remove_nodes ("Chunk");
	}
	_expected = attribute (_other.get (), "revision");
	_session.add_extra_xml (*_other.release ());
	_other = std::move (previous);
	_session.set_dirty ();
}

XMLNode&
SubtitleCommand::get_state () const
{
	auto* xml = new XMLNode (action);
	xml->set_property ("version", 1);
	xml->set_property ("expected", _expected);
	xml->set_property ("settings-only", _settings_only);
	xml->add_child_copy (*_other);
	return *xml;
}

SubtitleCommand*
SubtitleCommand::restore (Session& session, const XMLNode& xml)
{
	bool settings_only;
	const auto expected = attribute (&xml, "expected");
	const auto* previous = xml.child (root);
	if (xml.name () != action || !xml.has_property_with_value ("version", "1") || expected.empty ()
	    || xml.children ().size () != 1 || !xml.get_property ("settings-only", settings_only)
	    || !previous || !valid (*previous, settings_only, true) || expected == attribute (previous, "revision")) {
		return nullptr;
	}
	return new SubtitleCommand (session, std::make_unique<XMLNode> (*previous), settings_only, expected);
}
