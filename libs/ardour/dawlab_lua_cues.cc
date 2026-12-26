/* SPDX-License-Identifier: GPL-3.0-or-later */
#include "dawlab_lua_cues.h"

#include <algorithm>
#include <charconv>
#include <cmath>
#include <memory>
#include <optional>
#include <string>
#include <thread>
#include <vector>

#include "LuaBridge/LuaBridge.h"
#include "pbd/uuid.h"
#include "ardour/audio_track.h"
#include "ardour/session.h"
#include "ardour/session_handle.h"

#include "../../gtk2_ardour/dub_navigation.h"

using namespace ARDOUR;

namespace {

struct Error {
	const char* code;
	std::string detail;
};

[[noreturn]] void
invalid ()
{
	throw Error {"invalid_argument", "Проверьте параметры запроса реплик."};
}

[[noreturn]] void
stale ()
{
	throw Error {"stale", "Список изменился. Получите реплики заново."};
}

struct Query {
	std::string track, version, id;
	std::optional<std::string> role;
	bool active = false;
	size_t offset = 0, limit = 25;
};

std::string
string_at (lua_State* L, int index, size_t max)
{
	if (lua_type (L, index) != LUA_TSTRING || lua_rawlen (L, index) > max) {
		invalid ();
	}
	size_t size;
	const char* data = lua_tolstring (L, index, &size);
	if (!g_utf8_validate (data, size, nullptr)) {
		invalid ();
	}
	return {data, size};
}

/* Reject typos and coercions. lua_next reads raw fields without invoking
 * user code (in particular, no __index that can close the session). */
Query
arguments (lua_State* L, bool locate)
{
	Query q;
	if (lua_gettop (L) != 1 || !lua_istable (L, 1) || lua_getmetatable (L, 1)) {
		invalid ();
	}
	lua_pushnil (L);
	while (lua_next (L, 1)) {
		auto key = string_at (L, -2, 16);
		if (key == "track") {
			q.track = string_at (L, -1, 20);
			if (q.track.empty () || q.track.find_first_not_of ("0123456789") != std::string::npos) {
				invalid ();
			}
		} else if (key == "role") {
			q.role = string_at (L, -1, 4096);
		} else if (key == "active_only" && lua_isboolean (L, -1)) {
			q.active = lua_toboolean (L, -1);
		} else if (key == "if_version") {
			q.version = string_at (L, -1, 64);
			if (q.version.size () != 64 || q.version.find_first_not_of ("0123456789abcdef") != std::string::npos) {
				invalid ();
			}
		} else if (locate && key == "cue_id") {
			q.id = string_at (L, -1, 70);
		} else if (!locate && key == "offset" && lua_isinteger (L, -1)) {
			auto offset = lua_tointeger (L, -1);
			if (offset < 0 || offset > 100000) {
				invalid ();
			}
			q.offset = offset;
		} else if (!locate && key == "limit" && lua_isinteger (L, -1)) {
			auto limit = lua_tointeger (L, -1);
			if (limit < 1 || limit > 100) {
				invalid ();
			}
			q.limit = limit;
		} else {
			invalid ();
		}
		lua_pop (L, 1);
	}
	if ((locate && q.id.empty ()) || ((locate || q.offset) && q.version.empty ())) {
		invalid ();
	}
	return q;
}

std::string
folded (const std::string& value)
{
	if (!g_utf8_validate (value.data (), value.size (), nullptr)) {
		return {};
	}
	auto* fold = g_utf8_casefold (value.c_str (), value.size ());
	auto* norm = g_utf8_normalize (fold, -1, G_NORMALIZE_ALL_COMPOSE);
	std::string key (g_strstrip (norm));
	g_free (norm);
	g_free (fold);
	return key;
}

std::string
digest (const std::string& text)
{
	std::unique_ptr<gchar, decltype (&g_free)> hash (g_compute_checksum_for_data (
	    G_CHECKSUM_SHA256, reinterpret_cast<const guchar*> (text.data ()), text.size ()), g_free);
	return hash.get ();
}

struct Scope {
	std::string name, pattern;
	bool match = true, lane = false, visible = true;
	int64_t lead = 2000, offset = 0;

	void read (const XMLNode* settings)
	{
		settings->get_property ("pattern", pattern);
		if (pattern.size () > 4096) {
			throw Error {"filter", "Слишком длинное выражение для фильтра ролей."};
		}
		settings->get_property ("match", match);
		settings->get_property ("visible", visible);
		settings->get_property ("lane", lane);
		settings->get_property ("lead-ms", lead);
		settings->get_property ("offset-ms", offset);
		lead = std::clamp<int64_t> (lead, 0, 30000);
		offset = std::clamp<int64_t> (offset, -86400000, 86400000);
	}
};

struct Page {
	struct Row {
		std::string id, actor, text;
		Dubbing::Span span;
		bool active;
	};
	std::vector<Row> rows;
	std::string version, warning;
	size_t count = 0;
	int64_t position, lead, offset;
	samplepos_t target = -1;
	bool play;
};

/* Exactly one cache per non-RT interpreter activation. Never retain XML
 * nodes, route pointers or references to a Lua table across calls. */
struct Reader : SessionHandlePtr {
	explicit Reader (Session* s) : SessionHandlePtr (s) {}

	const std::thread::id owner = std::this_thread::get_id ();
	const std::string activation = PBD::UUID ().to_s ();
	std::vector<std::string> chunks;
	std::vector<Dubbing::Cue> rows;
	std::vector<size_t> selection;
	std::string hash, warning, selection_key;

	Scope document (const Query& q)
	{
		Scope scope;
		if (!q.track.empty ()) {
			auto routes = _session->get_routes ();
			for (auto const& route : *routes) {
				if (route->id ().to_s () == q.track && std::dynamic_pointer_cast<AudioTrack> (route)) {
					scope.name = route->name ();
					break;
				}
			}
			if (scope.name.empty ()) {
				if (!q.version.empty ()) {
					stale ();
				}
				throw Error {"track", "Аудиодорожка не найдена."};
			}
		}

		auto const* xml = _session->extra_xml ("DAWLabSubtitles");
		if (xml && !xml->has_property_with_value ("version", "1")) {
			throw Error {"document", "Неизвестная версия субтитров."};
		}
		std::vector<const std::string*> blocks;
		constexpr size_t max_bytes = 32 * 1024 * 1024;
		if (xml && xml->property ("source")) {
			auto settings = xml;
			size_t total = 0;
			for (auto const* child : xml->children ()) {
				if (child->name () == "Chunk") {
					auto const& value = child->child_content ();
					total += value.size ();
					if (value.empty () || value.size () > 262144 || value.size () % 4 ||
					    blocks.size () >= 171 || total > (max_bytes + 2) / 3 * 4) {
						throw Error {"document", "Недопустимый размер фрагментов субтитров."};
					}
					blocks.push_back (&value);
				} else if (!q.track.empty () && child->name () == "Track" && child->has_property_with_value ("id", q.track)) {
					settings = child;
				}
			}
			if (blocks.empty ()) {
				throw Error {"document", "Нет встроенных данных субтитров."};
			}
			scope.read (settings);
		}
		/* Do not trust revision/document-id alone, including after Undo. */
		if (!hash.empty () && std::equal (blocks.begin (), blocks.end (), chunks.begin (), chunks.end (),
		                                 [] (const std::string* a, const std::string& b) { return *a == b; })) {
			return scope;
		}
		hash.clear ();
		selection_key.clear ();
		chunks.clear ();
		rows.clear ();
		warning.clear ();
		std::string bytes;
		for (auto const* block : blocks) {
			/* GLib skips non-base64 bytes. Refuse malformed blocks instead of
			 * silently locating against a partially decoded document. */
			const auto padding = block->find ('=');
			const auto end = padding == std::string::npos ? block->size () : padding;
			if (block->size () - end > 2 || block->find_first_not_of ('=', end) != std::string::npos ||
			    !std::all_of (block->begin (), block->begin () + end, [] (char c) {
				    return g_ascii_isalnum (c) || c == '+' || c == '/';
			    })) {
				throw Error {"document", "Повреждён фрагмент субтитров."};
			}
			gsize count = 0;
			std::unique_ptr<guchar, decltype (&g_free)> data (g_base64_decode (block->c_str (), &count), g_free);
			if (!count || count > max_bytes - bytes.size ()) {
				throw Error {"document", "Повреждены встроенные субтитры."};
			}
			bytes.append (reinterpret_cast<const char*> (data.get ()), count);
			chunks.push_back (*block);
		}
		if (!bytes.empty () && !Dubbing::parse (bytes, rows, warning)) {
			throw Error {"document", warning};
		}
		hash = digest (bytes);
		return scope;
	}

	void select (const Scope& s, const Query& q)
	{
		std::vector<size_t> ids;
		if (s.match && s.pattern.empty () && !q.track.empty ()) {
			const auto name = folded (s.name);
			for (size_t i = 0; i < rows.size (); ++i) {
				if (!rows[i].actor.empty () && folded (rows[i].actor) == name) {
					ids.push_back (i);
				}
			}
		}
		std::string error;
		if (ids.empty () && !Dubbing::filter (s.pattern, rows, ids, error)) {
			throw Error {"filter", error};
		}
		/* Explicit role narrows the editor's list, never broadens it. */
		const auto role = q.role ? folded (*q.role) : "";
		ids.erase (std::remove_if (ids.begin (), ids.end (), [&] (size_t i) {
			return rows[i].end_ms + s.offset <= 0 || (q.role && folded (rows[i].actor) != role);
		}), ids.end ());
		selection.swap (ids);
	}

	Page query (const Query& q)
	{
		if (owner != std::this_thread::get_id ()) {
			throw Error {"thread", "Вызов вне потока владельца Lua."};
		}
		if (!_session || _session->deletion_in_progress () || _session->sample_rate () <= 0) {
			throw Error {"session", "Сессия недоступна."};
		}
		const auto s = document (q);
		const auto rate = _session->sample_rate ();
		Page page;
		page.play = _session->config.get_auto_play ();
		page.position = static_cast<int64_t> (_session->transport_sample () * 1000.0 / rate);
		page.warning = warning;
		page.offset = s.offset;
		page.lead = s.lead;

		std::string key = activation + hash + ":" + q.track + ":" + std::to_string (s.offset) + (s.match ? ":1:" : ":0:");
		for (auto const* value : {&s.name, &s.pattern}) {
			key += std::to_string (value->size ()) + ":" + *value;
		}
		if (q.role) {
			key += ":" + *q.role;
		}
		key = digest (key);
		std::string version = key + ":" + std::to_string (s.lead) + ":" + std::to_string (rate) + ":";
		for (bool flag : {s.visible, s.lane, page.play, q.active}) {
			version += flag ? '1' : '0';
		}
		if (q.active) {
			version += ":" + std::to_string (page.position);
		}
		page.version = digest (version);
		if (!q.version.empty () && q.version != page.version) {
			stale ();
		}
		if (key != selection_key) {
			select (s, q);
			selection_key = key;
		}

		const auto prefix = page.version + ":";
		auto append = [&] (size_t index) {
			auto const& row = rows[index];
			auto span = Dubbing::span (row, s.offset, s.lead);
			bool active = span.start <= page.position && page.position < span.end;
			if (!q.active || active) {
				page.rows.push_back ({prefix + std::to_string (index), row.actor, row.text, span, active});
			}
		};
		if (!q.id.empty ()) {
			size_t index = 0;
			if (q.id.compare (0, prefix.size (), prefix) != 0) {
				stale ();
			}
			auto end = q.id.data () + q.id.size ();
			auto parsed = std::from_chars (q.id.data () + prefix.size (), end, index);
			if (parsed.ec != std::errc () || parsed.ptr != end || prefix + std::to_string (index) != q.id ||
			    !std::binary_search (selection.begin (), selection.end (), index)) {
				invalid ();
			}
			append (index);
			if (page.rows.empty ()) {
				invalid ();
			}
			page.target = std::llround (page.rows.front ().span.locate * (rate / 1000.0));
			/* No Lua calls or UI dispatch between the live checks and the
			 * request. Even pending record + Auto Play can start a take. */
			if (_session->deletion_in_progress () || page.play != _session->config.get_auto_play () ||
			    rate != _session->sample_rate () ||
			    (q.active && page.position != static_cast<int64_t> (_session->transport_sample () * 1000.0 / rate))) {
				stale ();
			}
			if (_session->get_record_enabled ()) {
				throw Error {"record", "Переход запрещён при записи или готовности к ней."};
			}
			_session->request_locate (page.target, false, RollIfAppropriate);
			return page;
		}

		size_t budget = 65536;
		page.count = q.active ? 0 : selection.size ();
		for (size_t pos = q.active ? 0 : q.offset; pos < selection.size (); ++pos) {
			const size_t i = selection[pos];
			if (q.active) {
				if (page.position < 0 || rows[i].start_ms + s.offset > page.position) {
					break;
				}
				if (rows[i].end_ms + s.offset <= page.position) {
					continue;
				}
				++page.count;
				if (page.count <= q.offset) {
					continue;
				}
			}
			if (page.rows.size () == q.limit || !budget) {
				if (!q.active) {
					break;
				}
				continue;
			}
			append (i);
			budget -= std::min (budget, rows[i].actor.size () + rows[i].text.size ());
		}
		return page;
	}
};

void
field (lua_State* L, const char* key, const std::string& value)
{
	lua_pushlstring (L, value.data (), value.size ());
	lua_setfield (L, -2, key);
}

void
number (lua_State* L, const char* key, lua_Integer value)
{
	lua_pushinteger (L, value);
	lua_setfield (L, -2, key);
}

void
push (lua_State* L, const Query& q, const Page& page)
{
	lua_newtable (L);
	field (L, "version", page.version);
	field (L, "warning", page.warning);
	number (L, "playhead_ms", page.position);
	number (L, "lead_ms", page.lead);
	number (L, "offset_ms", page.offset);
	lua_pushboolean (L, page.play);
	lua_setfield (L, -2, "auto_play");
	if (page.target >= 0) {
		number (L, "target_sample", page.target);
	} else {
		number (L, "count", page.count);
		number (L, "offset", q.offset);
		if (q.offset + page.rows.size () < page.count) {
			number (L, "next_offset", q.offset + page.rows.size ());
		}
	}
	lua_createtable (L, page.rows.size (), 0);
	int i = 0;
	for (auto const& row : page.rows) {
		lua_createtable (L, 0, 7);
		field (L, "id", row.id);
		field (L, "actor", row.actor);
		field (L, "text", row.text);
		number (L, "start_ms", row.span.start);
		number (L, "end_ms", row.span.end);
		number (L, "locate_ms", row.span.locate);
		lua_pushboolean (L, row.active);
		lua_setfield (L, -2, "active");
		lua_rawseti (L, -2, ++i);
	}
	lua_setfield (L, -2, "rows");
}

char registry_key;
constexpr char slot_name[] = "ARDOUR.DAWLab.Reader";

Reader**
reader_slot (lua_State* L, int index)
{
	if (lua_type (L, index) != LUA_TUSERDATA || lua_rawlen (L, index) != sizeof (Reader*)) {
		return nullptr;
	}
	return static_cast<Reader**> (luaL_testudata (L, index, slot_name));
}

Reader**
slot (lua_State* L)
{
	lua_rawgetp (L, LUA_REGISTRYINDEX, &registry_key);
	auto** ptr = reader_slot (L, -1);
	lua_pop (L, 1);
	return ptr;
}

int
call (lua_State* L, bool locate)
{
	try {
		const Query q = arguments (L, locate);
		auto** ptr = slot (L);
		if (!ptr || !*ptr) {
			throw Error {"session", "Нет открытой сессии."};
		}
		const Page page = (*ptr)->query (q);
		push (L, q, page);
		return 1;
	} catch (const Error& e) {
		lua_pushnil (L);
		lua_pushstring (L, e.code);
		lua_pushlstring (L, e.detail.data (), e.detail.size ());
	} catch (const std::exception&) {
		lua_pushnil (L);
		lua_pushliteral (L, "internal");
		lua_pushliteral (L, "Ошибка обработки реплик.");
	}
	return 3;
}

} // namespace

void
DawlabLua::bind (lua_State* L)
{
	auto** ptr = static_cast<Reader**> (lua_newuserdata (L, sizeof (Reader*)));
	*ptr = nullptr;
	luaL_newmetatable (L, slot_name);
	lua_pushcfunction (L, [] (lua_State* state) {
		if (auto** p = reader_slot (state, 1)) {
			delete *p;
			*p = nullptr;
		}
		return 0;
	});
	lua_setfield (L, -2, "__gc");
	lua_setmetatable (L, -2);
	lua_rawsetp (L, LUA_REGISTRYINDEX, &registry_key);

	luabridge::getGlobalNamespace (L)
	    .beginNamespace ("ARDOUR")
	    .beginNamespace ("DAWLab")
	    .addCFunction ("cues_list", [] (lua_State* state) { return call (state, false); })
	    .addCFunction ("cues_locate", [] (lua_State* state) { return call (state, true); })
	    .endNamespace ()
	    .endNamespace ();
}

void
DawlabLua::set_session (lua_State* L, Session* s)
{
	/* A saved Lua function also looks up this slot on every invocation.
	 * Even rebinding the same Session* creates an independent generation. */
	if (auto** ptr = slot (L)) {
		delete *ptr;
		*ptr = nullptr;
		if (s) {
			*ptr = new Reader (s);
		}
	}
}
