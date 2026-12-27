// SPDX-License-Identifier: GPL-2.0-or-later
#pragma once

#include <algorithm>
#include <array>
#include <cstddef>
#include <cstdio>
#include <cstring>
#include <memory>
#include <string>
#include <string_view>
#include <vector>

#include <glib.h>
#include <libxml/tree.h>
#include "pbd/gstdio_compat.h"
#include "pbd/xml++.h"
#include "pending_fades.h"

namespace ARDOUR {
namespace PendingXML {

// A single checkpoint owns all fragments, in document order. Only Writer
// can turn PBD nodes and the typed fade tail into stored bytes. No raw XML is
// accepted. The pointers refer to playlist parents in the very same tree.
// Discard everything on failure. Never share fragments across edits.
class Regions {
public:
	template <typename Range>
	void collect (XMLNode const& playlist, Range const& regions);

private:
	friend class Writer;
	struct Part {
		XMLNode const* playlist;
		std::vector<std::string> chunks;
	};
	std::vector<Part> parts;
	bool valid = true;
};

// Stream the existing PBD tree into the session's temporary file.
// XMLNode only distinguishes text from elements, as does PBD's writenode.
class Writer {
public:
	explicit Writer (FILE* f, Regions const* r = nullptr) : file (f), regions (r) {}

	bool write (XMLNode const& root)
	{
		return (!regions || regions->valid) && !root.is_content () && append ("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n") &&
		       node (root) && (!regions || cursor == regions->parts.size ()) && append ("\n") && drain ();
	}

private:
	friend class Regions;
	explicit Writer (std::vector<std::string>& chunks) : file (nullptr), fragment (&chunks) {}

	FILE* file;
	std::vector<std::string>* fragment = nullptr;
	Regions const* regions = nullptr;
	size_t cursor = 0;
	char buffer[32768];
	size_t used = 0;

	// A playlist often repeats the same four fade curves. Own a few
	// validated text nodes for this fragment only. Each region's XML
	// is destroyed before the next region is built.
	std::array<std::string, 4> plain_text;
	size_t next_text = 0;

	bool drain ()
	{
		if (fragment) {
			// Do not grow a single multi-megabyte string by doubling.
			// Each byte is retained once until the checkpoint is written.
			if (used) fragment->emplace_back (buffer, used);
		} else if (used && std::fwrite (buffer, 1, used, file) != used) {
			return false;
		}
		used = 0;
		return true;
	}

	bool append (std::string_view s)
	{
		while (!s.empty ()) {
			if (used == sizeof buffer && !drain ()) {
				return false;
			}
			const size_t n = std::min (sizeof buffer - used, s.size ());
			std::memcpy (buffer + used, s.data (), n);
			used += n;
			s.remove_prefix (n);
		}
		return true;
	}

	static bool valid_name (std::string const& s)
	{
		return s.find ('\0') == std::string::npos && xmlValidateName (reinterpret_cast<xmlChar const*> (s.c_str ()), 0) == 0;
	}

	bool escaped (std::string const& s, bool attribute)
	{
		// Quotes, tabs and line feeds have different rules in attributes.
		const bool remember = fragment && !attribute && s.size () >= 256 && s.size () <= 4096;
		if (remember) {
			for (auto const& text : plain_text) {
				if (text == s) {
					return append (s);
				}
			}
		}
		const char* start = s.data ();
		const char* end = start + s.size ();
		for (const char* p = start; p < end; ++p) {
			std::string_view escape;
			switch (*p) {
			case '&': escape = "&amp;"; break;
			case '<': escape = "&lt;"; break;
			case '>': escape = "&gt;"; break;
			case '"': if (!attribute) continue; escape = "&quot;"; break;
			case '\t': if (!attribute) continue; escape = "&#9;"; break;
			case '\n': if (!attribute) continue; escape = "&#10;"; break;
			case '\r': escape = "&#13;"; break;
			default:
				const auto c = static_cast<unsigned char> (*p);
				if (c < 0x20) {
					return false;
				}
				if (c >= 0x80) {
					const auto u = g_utf8_get_char_validated (p, std::min<std::ptrdiff_t> (end - p, 4));
					if (u > 0x10ffff || u == 0xfffe || u == 0xffff) {
						return false;
					}
					p = g_utf8_next_char (p) - 1;
				}
				continue;
			}
			if (!append ({start, static_cast<size_t> (p - start)}) || !append (escape)) {
				return false;
			}
			start = p + 1;
		}
		// An escape advances start. Only reuse exact, unescaped input.
		if (remember && start == s.data ()) {
			plain_text[next_text++ % plain_text.size ()] = s;
		}
		return append ({start, static_cast<size_t> (end - start)});
	}

	bool property (std::string const& name, std::string const& value)
	{
		return valid_name (name) && append (" ") && append (name) &&
		       append ("=\"") && escaped (value, true) && append ("\"");
	}

	bool fade_children (Fades const& fades)
	{
		for (size_t i = 0; i < fades.size (); ++i) {
			auto const& fade = fades[i];
			if (!append ("<") || !append (fade_tags[i]) || !append ("><") || !append (list_tag)) {
				return false;
			}
			for (auto const& p : fade.properties) {
				if (!property (p.name, p.value)) {
					return false;
				}
			}
			if (fade.events.empty () || !append ("><") || !append (events_tag) || !append (">") ||
			    !escaped (fade.events, false) || !append ("</") || !append (events_tag) ||
			    !append ("></") || !append (list_tag) || !append ("></") || !append (fade_tags[i]) || !append (">")) {
				return false;
			}
		}
		return true;
	}

	bool node (XMLNode const& n, Fades const* fades = nullptr)
	{
		if (n.is_content ()) {
			return escaped (n.content (), false);
		}
		if (!valid_name (n.name ()) || !append ("<") || !append (n.name ())) {
			return false;
		}
		for (auto const* p : n.properties ()) {
			if (!property (p->name (), p->value ())) {
				return false;
			}
		}
		const bool has_regions = regions && cursor < regions->parts.size () &&
		                         regions->parts[cursor].playlist == &n;
		if (n.children ().empty () && !has_regions && !fades) {
			return append ("/>");
		}
		if (!append (">")) {
			return false;
		}
		if (has_regions) {
			for (auto const& chunk : regions->parts[cursor++].chunks) {
				if (!append (chunk)) return false;
			}
		}
		for (auto const* c : n.children ()) {
			if (!node (*c)) {
				return false;
			}
		}
		if (fades && !fade_children (*fades)) {
			return false;
		}
		return append ("</") && append (n.name ()) && append (">");
	}
};

// Serialize each region while its nodes are hot, then release them before
// constructing the next one. Preserve the region read lock, FadeEventCache
// and the order relative to any following extra XML. Plain saves keep the
// complete tree and the existing libxml writer.
template <typename Range>
void
Regions::collect (XMLNode const& playlist, Range const& regions)
{
	if (!valid || regions.empty ()) {
		return;
	}
	parts.push_back ({&playlist, {}});
	Writer writer (parts.back ().chunks);
	for (auto const& r : regions) {
		std::optional<Fades> fades;
		std::unique_ptr<XMLNode> state (&region_state (*r, fades));
		if (!writer.node (*state, fades ? &*fades : nullptr)) {
			valid = false;
			return;
		}
	}
	valid = writer.drain ();
}

// Takes ownership even on errors. A failure during flush or close is a
// failed save: the caller must keep both the old snapshot and capture log.
inline bool
write_and_close (XMLNode const& root, FILE* stream, Regions const* regions = nullptr)
{
	auto close = [] (FILE* f) { std::fclose (f); };
	std::unique_ptr<FILE, decltype (close)> file (stream, close);
	if (!file) {
		return false;
	}
	const bool ok = Writer (file.get (), regions).write (root) &&
	                std::fflush (file.get ()) == 0 && !std::ferror (file.get ());
	return std::fclose (file.release ()) == 0 && ok;
}

inline bool
write_pending (XMLTree const& tree, std::string const& path, Regions const* regions = nullptr)
{
	return tree.root () && !tree.compression () && path.find ('\0') == std::string::npos &&
	       write_and_close (*tree.root (), g_fopen (path.c_str (), "wb"), regions);
}

} // namespace PendingXML
} // namespace ARDOUR
