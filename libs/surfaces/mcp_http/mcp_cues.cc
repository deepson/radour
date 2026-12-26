/* SPDX-License-Identifier: GPL-3.0-or-later */
#include "mcp_cues.h"
#include "mcp_owner.h"

#include <algorithm>
#include <charconv>
#include <cmath>
#include <map>
#include <optional>
#include <stdexcept>
#include <tuple>

#include "pbd/uuid.h"
#include "pbd/xml++.h"
#include "ardour/audio_track.h"
#include "ardour/session.h"

#include "../../../gtk2_ardour/dub_navigation.h"

using namespace ArdourSurface;

namespace {

constexpr char name[] = "DAWLabSubtitles";
constexpr size_t max_bytes = 32 * 1024 * 1024;

std::string
folded (DawCueBytes value)
{
	if (!value.size || !g_utf8_validate (value.data, value.size, nullptr)) {
		return {};
	}
	auto* fold = g_utf8_casefold (value.data, value.size);
	auto* norm = g_utf8_normalize (fold, -1, G_NORMALIZE_ALL_COMPOSE);
	std::string key (g_strstrip (norm));
	g_free (norm);
	g_free (fold);
	return key;
}

void
check_running (const std::atomic<bool>& running)
{
	if (!running) {
		throw std::runtime_error ("MCP is stopping");
	}
}

[[noreturn]] void
stale ()
{
	throw std::runtime_error ("Subtitles changed, list cues again");
}

using Chunks = std::vector<std::shared_ptr<const std::string>>;

struct Snapshot {
	Chunks chunks;
	std::string pattern, track_name;
	int64_t lead = 2000, offset = 0;
	bool match = true, lane = false, visible = true;

	auto identity () const { return std::tie (pattern, track_name, lead, offset, match, lane, visible, chunks); }
};

Snapshot
snapshot (const XMLNode* xml, const CueQuery& query, const std::string& track_name, const Chunks& previous,
          const std::atomic<bool>& running, const std::shared_ptr<const void>& frozen, bool recheck = false)
{
	Snapshot doc;
	if (!query.track.empty () && track_name.empty ()) {
		if (recheck || !query.if_version.empty ()) {
			stale ();
		}
		throw std::invalid_argument ("Audio track not found");
	}
	doc.track_name = track_name;
	if (!xml || !xml->property ("source")) {
		return doc;
	}
	/* Legacy embedded documents may lack a version. Never reinterpret
	 * a new schema as a v1 page or reuse IDs from a previous snapshot. */
	if (xml->property ("version") && xml->property ("version")->value () != "1") {
		if (recheck || !query.if_version.empty ()) {
			stale ();
		}
		throw std::runtime_error ("Unsupported subtitle version");
	}
	/* Only embedded bytes are admissible. Never read or return source paths.
	 * Compare content even when document-id or revision appears unchanged.
	 * Equal blocks reuse their immutable handles, including on legacy XML. */
	auto settings = xml;
	size_t total = 0;
	doc.chunks.reserve (std::min<size_t> (xml->children ().size (), 171));
	for (auto const* child : xml->children ()) {
		check_running (running);
		if (child->name () == "Chunk") {
			auto const& value = child->child_content ();
			total += value.size ();
			const size_t i = doc.chunks.size ();
			if (value.empty () || value.size () > 262144 || total > (max_bytes + 2) / 3 * 4 || i >= 171) {
				throw std::runtime_error ("Invalid embedded subtitles");
			}
			if (i < previous.size () && (previous[i].get () == &value || *previous[i] == value)) {
				doc.chunks.push_back (previous[i]);
			} else if (recheck) {
				stale ();
			} else if (frozen) {
				/* Aliasing pointer: the activation snapshot owns this text. */
				doc.chunks.emplace_back (frozen, &value);
			} else {
				doc.chunks.push_back (std::make_shared<const std::string> (value));
			}
		} else if (!query.track.empty () && child->name () == "Track" && child->has_property_with_value ("id", query.track)) {
			settings = child;
		}
	}
	settings->get_property ("lead-ms", doc.lead);
	settings->get_property ("offset-ms", doc.offset);
	settings->get_property ("match", doc.match);
	settings->get_property ("lane", doc.lane);
	settings->get_property ("visible", doc.visible);
	settings->get_property ("pattern", doc.pattern);
	doc.lead = std::clamp<int64_t> (doc.lead, 0, 30000);
	doc.offset = std::clamp<int64_t> (doc.offset, -86400000, 86400000);
	return doc;
}

std::string
sha256 (const std::string& bytes)
{
	std::unique_ptr<gchar, decltype (&g_free)> hash (g_compute_checksum_for_data (
	    G_CHECKSUM_SHA256, reinterpret_cast<const guchar*> (bytes.data ()), bytes.size ()), g_free);
	return hash.get ();
}

/* Pages from one list share a version. Playhead movement affects membership
 * only for active-only lists. Length prefixes allow punctuation in names
 * and regexes without ambiguity. */
std::string
list_version (const std::string& prefix, const Snapshot& doc, const CuePage& page, bool active_only)
{
	std::string key = prefix;
	for (auto const* value : {&doc.track_name, &doc.pattern}) {
		key += std::to_string (value->size ()) + ":" + *value;
	}
	key += ":" + std::to_string (doc.lead) + ":" + std::to_string (doc.offset) + ":";
	for (bool flag : {doc.match, doc.lane, doc.visible, page.auto_play, page.snapshot_only, active_only}) {
		key += flag ? '1' : '0';
	}
	if (active_only) {
		key += ":" + std::to_string (page.playhead_ms);
	}
	return sha256 (key);
}

std::vector<size_t>
matches (const Snapshot& doc, const DawCueResult* parsed, const std::atomic<bool>& running)
{
	std::vector<size_t> ids;
	const auto* rows = parsed ? parsed->cues : nullptr;
	const size_t count = parsed ? parsed->count : 0;
	if (doc.match && doc.pattern.empty () && !doc.track_name.empty ()) {
		auto key = folded (Dubbing::Detail::bytes (doc.track_name));
		for (size_t i = 0; i < count; ++i) {
			check_running (running);
			if (rows[i].actor.size && folded (rows[i].actor) == key) {
				ids.push_back (i);
			}
		}
	}
	if (ids.empty ()) {
		std::vector<DawCueBytes> actors;
		actors.reserve (count);
		for (size_t i = 0; i < count; ++i) {
			actors.push_back (rows[i].actor);
		}
		check_running (running);
		std::string error;
		Dubbing::Detail::Result result (daw_cues_filter (Dubbing::Detail::bytes (doc.pattern), actors.data (), count), daw_cues_free);
		if (!Dubbing::Detail::check (result, error)) {
			throw std::runtime_error (error);
		}
		if (result->count) {
			ids.assign (result->indices, result->indices + result->count);
		}
	}
	ids.erase (std::remove_if (ids.begin (), ids.end (), [&] (size_t i) {
		check_running (running);
		return rows[i].end_ms + doc.offset <= 0;
	}), ids.end ());
	return ids;
}

/* Keep the digest:track:index wire format. Validate the entire suffix
 * and membership without allocating a string per candidate. */
std::optional<size_t>
selected_id (const std::string& id, const std::string& prefix, const std::vector<size_t>& ids)
{
	if (id.compare (0, prefix.size (), prefix) == 0) {
		size_t i = 0;
		auto* end = id.data () + id.size ();
		auto parsed = std::from_chars (id.data () + prefix.size (), end, i);
		if (parsed.ec == std::errc () && parsed.ptr == end && prefix + std::to_string (i) == id &&
		    std::binary_search (ids.begin (), ids.end (), i)) {
			return i;
		}
	}
	return {};
}

} // namespace

struct MCPCues::Document {
	Chunks chunks;
	/* Rust owns every row and string until the last immutable document
	 * is dropped. Only page output crosses into owning C++ strings. */
	Dubbing::Detail::Result parsed {nullptr, daw_cues_free};
	std::string hash, warning;
};

struct MCPCues::Selection {
	std::string track, track_name, pattern;
	bool match;
	int64_t offset;
	std::vector<size_t> ids;
};

struct MCPCues::Listing {
	Snapshot snapshot;
	std::string version;
	bool auto_play;
};

struct MCPCues::Activation {
	std::unique_ptr<const XMLNode> xml;
	std::map<std::string, std::string> tracks;
	bool auto_play;
	int64_t playhead_ms;
};

MCPCues::MCPCues (ARDOUR::Session& session, PBD::EventLoop* owner, const std::atomic<bool>& running)
	: _ui (dynamic_cast<BaseUI*> (owner))
	, _session (_ui ? &session : nullptr)
	, _running (running)
	, _activation_id (PBD::UUID ().to_s ())
{
	/* Lua's EventLoop::call_slot runs inline on the calling thread. Copy
	 * all cue inputs during activation, before the service thread starts.
	 * Never retain route references or read live configuration in queries. */
	if (!_ui) {
		auto state = std::make_shared<Activation> ();
		if (auto* xml = session.extra_xml (name)) {
			state->xml.reset (new XMLNode (*xml));
		}
		auto routes = session.get_routes ();
		for (auto const& route : *routes) {
			if (std::dynamic_pointer_cast<ARDOUR::AudioTrack> (route)) {
				state->tracks.emplace (route->id ().to_s (), route->name ());
			}
		}
		state->auto_play = session.config.get_auto_play ();
		state->playhead_ms = static_cast<int64_t> (session.transport_sample () * 1000. / session.sample_rate ());
		_headless = state;
	}
}

CuePage
MCPCues::query (const CueQuery& query) const
{
	if (!query.limit || query.limit > 100 || query.offset > 100000 || query.cue_id.size () > 96 || query.track.size () > 20) {
		throw std::invalid_argument ("Invalid cue arguments");
	}
	std::lock_guard<std::mutex> guard (_query_lock);
	check_running (_running);
	CuePage page;
	Snapshot doc;
	bool active_only = query.active_only;
	/* A client returning a version and valid ID from the last ordinary
	 * list already supplied the initial snapshot. Resolve against that
	 * immutable selection, then compare every byte and setting on the
	 * owner immediately before locating. Active lists depend on time. */
	std::optional<size_t> listed;
	if (_listing && !query.cue_id.empty () && !active_only && query.if_version == _listing->version &&
	    query.track == _selection->track) {
		listed = selected_id (query.cue_id, _document->hash + ":" + query.track + ":", _selection->ids);
	}
	static const Chunks empty;
	auto capture_live = [&] (bool recheck) {
		if (_session->deletion_in_progress ()) {
			throw std::runtime_error ("Session is closing");
		}
		std::string track_name;
		if (!query.track.empty ()) {
			auto routes = _session->get_routes ();
			for (auto const& route : *routes) {
				if (route->id ().to_s () == query.track && std::dynamic_pointer_cast<ARDOUR::AudioTrack> (route)) {
					track_name = route->name ();
					break;
				}
			}
		}
		auto const play = _session->config.get_auto_play ();
		auto const position = static_cast<int64_t> (_session->transport_sample () * 1000. / _session->sample_rate ());
		if (!recheck) {
			page.auto_play = play;
			page.playhead_ms = position;
		} else if (page.auto_play != play || (active_only && page.playhead_ms != position)) {
			stale ();
		} else if (listed) {
			page.playhead_ms = position;
			auto& row = page.rows.front ();
			row.active = row.start_ms <= position && position < row.end_ms;
		}
		return snapshot (_session->extra_xml (name), query, track_name, _document ? _document->chunks : empty, _running, {}, recheck);
	};
	if (_headless) {
		/* Even a MustStop request_locate inspects live external sync
		 * settings. Do not bypass sync/record policy via force_locate. */
		if (!query.cue_id.empty ()) {
			throw std::runtime_error ("Cue locate requires a dispatching session owner; this host is snapshot-only");
		}
		auto track = _headless->tracks.find (query.track);
		doc = snapshot (_headless->xml.get (), query, track == _headless->tracks.end () ? "" : track->second,
		                _document ? _document->chunks : empty, _running, _headless);
		page.auto_play = _headless->auto_play;
		page.playhead_ms = _headless->playhead_ms;
		page.snapshot_only = true;
	} else if (listed) {
		doc = _listing->snapshot;
		page.auto_play = _listing->auto_play;
	} else {
		on_owner (*_ui, _running, [&] { doc = capture_live (false); });
	}
	page.lead_ms = doc.lead;
	page.offset_ms = doc.offset;

	/* All decoding, parsing, hashing, regex and pagination run off the UI.
	 * Drop the old rows before decoding a replacement. Publish only a fully
	 * built immutable entry. Invalid or interrupted work never becomes a hit. */
	check_running (_running);
	if (!_document || _document->chunks != doc.chunks) {
		_listing.reset ();
		_selection.reset ();
		_document.reset ();
		auto next = std::make_shared<Document> ();
		next->chunks = doc.chunks;
		std::string bytes;
		size_t capacity = 0;
		for (auto const& chunk : next->chunks) {
			capacity += (chunk->size () + 3) / 4 * 3;
		}
		bytes.reserve (std::min (capacity, max_bytes));
		for (auto const& chunk : next->chunks) {
			check_running (_running);
			gsize size = 0;
			std::unique_ptr<guchar, decltype (&g_free)> part (g_base64_decode (chunk->c_str (), &size), g_free);
			if (!size || size > max_bytes - bytes.size ()) {
				throw std::runtime_error ("Invalid embedded subtitles");
			}
			bytes.append (reinterpret_cast<char*> (part.get ()), size);
		}
		check_running (_running);
		if (!bytes.empty ()) {
			++_parses;
			next->parsed.reset (daw_cues_parse (Dubbing::Detail::bytes (bytes)));
			if (!Dubbing::Detail::check (next->parsed, next->warning)) {
				throw std::runtime_error (next->warning);
			}
		}
		check_running (_running);
		/* Two sessions can embed exactly the same ASS. A client carrying an
		 * old ID must not move the transport of a newly activated server,
		 * even if it omits ifVersion. Keep the opaque wire format and avoid
		 * concatenating a second copy of the full subtitle document. */
		next->hash = sha256 (_activation_id + ":" + sha256 (bytes));
		check_running (_running);
		_document = std::move (next);
	}
	page.warning = _document->warning;
	auto const* rows = _document->parsed ? _document->parsed->cues : nullptr;
	const std::string prefix = _document->hash + ":" + query.track + ":";
	page.version = list_version (prefix, doc, page, active_only);
	if (!query.if_version.empty () && query.if_version != page.version) {
		/* Locate accepts a version returned by either type of listing. */
		if (query.cue_id.empty () || active_only || query.if_version != list_version (prefix, doc, page, true)) {
			stale ();
		}
		active_only = true;
		page.version = query.if_version;
	}

	/* Cache just the last role selection. A seek or lead-in change leaves
	 * the expensive actor matches intact. Active overlaps are sampled live. */
	if (!_selection || std::tie (_selection->track, _selection->track_name, _selection->pattern, _selection->match, _selection->offset) !=
	                       std::tie (query.track, doc.track_name, doc.pattern, doc.match, doc.offset)) {
		_listing.reset ();
		_selection.reset ();
		auto next = std::make_shared<Selection> ();
		next->track = query.track;
		next->track_name = doc.track_name;
		next->pattern = doc.pattern;
		next->match = doc.match;
		next->offset = doc.offset;
		++_filters;
		next->ids = matches (doc, _document->parsed.get (), _running);
		check_running (_running);
		_selection = std::move (next);
	}
	auto const& ids = _selection->ids;
	size_t budget = 65536;
	auto append = [&] (size_t i) {
		check_running (_running);
		auto const& cue = rows[i];
		const auto span = Dubbing::span ({cue.start_ms, cue.end_ms, {}, {}}, doc.offset, doc.lead);
		bool const active = span.start <= page.playhead_ms && page.playhead_ms < span.end;
		if (active_only && !active) {
			return;
		}
		if (query.cue_id.empty () && active_only && (page.count++ < query.offset || page.rows.size () >= query.limit || !budget)) {
			return;
		}
		budget -= std::min (budget, cue.actor.size + cue.text.size);
		page.rows.push_back ({prefix + std::to_string (i), Dubbing::Detail::copy (cue.actor), Dubbing::Detail::copy (cue.text),
		                      span.start, span.end, span.locate, active});
	};
	if (query.cue_id.empty ()) {
		if (active_only) {
			for (auto i : ids) {
				if (rows[i].start_ms + doc.offset > page.playhead_ms) {
					break;
				}
				append (i);
			}
		} else {
			page.count = ids.size ();
			for (size_t pos = query.offset; pos < ids.size () && page.rows.size () < query.limit && budget; ++pos) {
				append (ids[pos]);
			}
		}
		check_running (_running);
		if (!_headless && !active_only && (!_listing || _listing->version != page.version)) {
			_listing = std::make_shared<const Listing> (Listing {std::move (doc), page.version, page.auto_play});
		}
		return page;
	}

	const auto selected = listed ? listed : selected_id (query.cue_id, prefix, ids);
	if (selected) {
		append (*selected);
	}
	if (page.rows.empty ()) {
		throw std::invalid_argument ("Cue not found in this document and scope");
	}
	check_running (_running);
	on_owner (*_ui, _running, [&] {
		if (capture_live (true).identity () != doc.identity ()) {
			stale ();
		}
		/* Auto-play with record pending can otherwise start a take. */
		if (_session->get_record_enabled ()) {
			throw std::runtime_error ("Cannot locate while recording or record-enabled");
		}
		page.target_sample = std::llround (page.rows.front ().locate_ms * (_session->sample_rate () / 1000.));
		check_running (_running);
		_session->request_locate (page.target_sample, false, ARDOUR::RollIfAppropriate);
	});
	return page;
}
