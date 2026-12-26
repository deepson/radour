/* SPDX-License-Identifier: GPL-3.0-or-later */
#pragma once

#include <algorithm>
#include <cstdlib>
#include <glib.h>
#include "dub_navigation.h"

namespace Dubbing {

/* GUI thread only. The controller owns the chronologically sorted rows.
 * Scope, search results and page slots always refer to the same source IDs.
 * Changing the document or role requires reset() before the next lookup. */
class CueBook
{
public:
	using Indices = std::vector<size_t>;
	static constexpr size_t page_size = 200;

	explicit CueBook (const std::vector<Cue>& rows) : _rows (rows) {}

	void reset (const Indices& scope)
	{
		_scope.clear ();
		for (size_t id : scope) {
			if (id < _rows.size () && (_scope.empty () || id > _scope.back ())) {
				_scope.push_back (id);
			}
		}
		_text.clear ();
		_actor.clear ();
		_ids.clear ();
		_events.clear ();
		_next = 0;
	}

	/* A new query supersedes even a partially scanned query. Cache only
	 * fields being searched, in scope order, across successive searches. */
	void search (const std::string& text, const std::string& actor)
	{
		_needle = fold (text);
		_role   = fold (actor);
		_next   = 0;
		_ids.clear ();
		_events.clear ();
		if (_needle.empty () && _role.empty ()) {
			_ids  = _scope;
			_next = _scope.size ();
			index_times ();
		}
	}

	bool pending () const { return _next < _scope.size (); }

	void scan (size_t count)
	{
		if (!pending ()) {
			return;
		}
		const size_t stop = _next + std::min (count, _scope.size () - _next);
		for (; _next < stop; ++_next) {
			const auto id = _scope[_next];
			const auto& row = _rows[id];
			if (matches (_actor, row.actor, _role) && matches (_text, row.text, _needle)) {
				_ids.push_back (id);
			}
		}
		if (!pending ()) {
			index_times ();
		}
	}

	const Indices& ids () const { return _ids; }
	size_t scope_size () const { return _scope.size (); }
	size_t pages () const { return (_ids.size () + page_size - 1) / page_size; }

	size_t source (size_t page, size_t slot) const
	{
		if (pending () || slot >= page_size || page >= pages ()) {
			return SIZE_MAX;
		}
		const size_t pos = page * page_size + slot;
		return pos < _ids.size () ? _ids[pos] : SIZE_MAX;
	}

	size_t position (size_t id) const
	{
		auto i = std::lower_bound (_ids.begin (), _ids.end (), id);
		return !pending () && i != _ids.end () && *i == id ? i - _ids.begin () : SIZE_MAX;
	}

	size_t adjacent (size_t id, int direction) const
	{
		const auto pos = position (id);
		if (pos == SIZE_MAX) {
			return SIZE_MAX;
		}
		if (direction < 0) {
			return pos ? _ids[pos - 1] : SIZE_MAX;
		}
		return pos + 1 < _ids.size () ? _ids[pos + 1] : SIZE_MAX;
	}

	/* Keyboard selection stops at the ends. Page moves keep the same slot
	 * where possible, including in a filtered list with a short last page. */
	enum class Move { Up, Down, PageUp, PageDown, First, Last };

	size_t moved (size_t id, Move move) const
	{
		const auto pos = position (id);
		if (pos == SIZE_MAX) {
			return SIZE_MAX;
		}
		switch (move) {
		case Move::First:    return _ids.front ();
		case Move::Last:     return _ids.back ();
		case Move::Up:       return _ids[pos ? pos - 1 : 0];
		case Move::Down:     return _ids[std::min (pos + 1, _ids.size () - 1)];
		case Move::PageUp:   return _ids[pos > page_size ? pos - page_size : 0];
		case Move::PageDown: return _ids[std::min (pos + page_size, _ids.size () - 1)];
		}
		return SIZE_MAX;
	}

	/* A locate into the preceding page must not steal the selected cue.
	 * The controller rounds milliseconds, the active interval uses floor. */
	bool hold_focus (const Cursor& focus, int64_t ms, int64_t offset, int64_t preroll, int64_t now) const
	{
		if (focus.index >= _rows.size ()) {
			return false;
		}
		const bool parked = std::abs (ms - focus.from) <= 1;
		if (focus.range_only) {
			return parked;
		}
		const auto cue = span (_rows[focus.index], offset, preroll);
		return (parked && now >= focus.requested_at && now - focus.requested_at < 250) ||
		       (ms + 1 >= cue.locate && ms < cue.start);
	}

	/* Half-open intervals in source time. A later start takes precedence,
	 * then the later source row on ties. A long line can resume repeatedly. */
	size_t active (int64_t ms) const
	{
		auto i = std::upper_bound (_events.begin (), _events.end (), ms,
		                           [] (int64_t t, const Event& e) { return t < e.time; });
		return i == _events.begin () ? SIZE_MAX : (--i)->id;
	}

private:
	static std::string fold (const std::string& value)
	{
		gchar* lower = g_utf8_casefold (value.c_str (), value.size ());
		gchar* normalized = g_utf8_normalize (lower, -1, G_NORMALIZE_ALL_COMPOSE);
		std::string result (g_strstrip (normalized));
		g_free (normalized);
		g_free (lower);
		return result;
	}

	bool matches (std::vector<std::string>& cache, const std::string& value, const std::string& needle)
	{
		if (needle.empty ()) {
			return true;
		}
		if (cache.empty ()) {
			cache.resize (_scope.size ());
		}
		auto& key = cache[_next];
		if (key.empty () && !value.empty ()) {
			key = fold (value);
		}
		return key.find (needle) != std::string::npos;
	}

	struct Event {
		int64_t time;
		size_t id;
	};

	void index_times ()
	{
		/* Stack ends strictly decrease. A newer line ending no earlier
		 * permanently masks the old one. Each ID is pushed/popped once. */
		Indices stack;
		auto expire = [&] (int64_t until) {
			while (!stack.empty () && _rows[stack.back ()].end_ms <= until) {
				const auto end = _rows[stack.back ()].end_ms;
				stack.pop_back ();
				_events.push_back ({end, stack.empty () ? SIZE_MAX : stack.back ()});
			}
		};
		for (size_t id : _ids) {
			const auto& row = _rows[id];
			expire (row.start_ms);
			while (!stack.empty () && _rows[stack.back ()].end_ms <= row.end_ms) {
				stack.pop_back ();
			}
			stack.push_back (id);
			_events.push_back ({row.start_ms, id});
		}
		expire (INT64_MAX);
	}

	const std::vector<Cue>& _rows;
	Indices _scope, _ids;
	std::vector<Event> _events;
	std::vector<std::string> _text, _actor;
	std::string _needle, _role;
	size_t _next = 0;
};

} // namespace Dubbing
