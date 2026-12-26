// SPDX-License-Identifier: GPL-2.0-or-later
#pragma once

#include <algorithm>
#include <cstddef>
#include <cstdio>
#include <cstring>
#include <memory>
#include <string>
#include <string_view>

#include <glib.h>
#include <libxml/tree.h>
#include "pbd/gstdio_compat.h"
#include "pbd/xml++.h"

namespace ARDOUR {
namespace PendingXML {

// Stream the existing PBD tree into the session's temporary file.
// XMLNode only distinguishes text from elements, as does PBD's writenode.
class Writer {
public:
	explicit Writer (FILE* f) : file (f) {}

	bool write (XMLNode const& root)
	{
		return !root.is_content () && append ("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n") &&
		       node (root) && append ("\n") && drain ();
	}

private:
	FILE* file;
	char buffer[32768];
	size_t used = 0;

	bool drain ()
	{
		if (used && std::fwrite (buffer, 1, used, file) != used) {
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
		return append ({start, static_cast<size_t> (end - start)});
	}

	bool node (XMLNode const& n)
	{
		if (n.is_content ()) {
			return escaped (n.content (), false);
		}
		if (!valid_name (n.name ()) || !append ("<") || !append (n.name ())) {
			return false;
		}
		for (auto const* p : n.properties ()) {
			if (!valid_name (p->name ()) || !append (" ") || !append (p->name ()) ||
			    !append ("=\"") || !escaped (p->value (), true) || !append ("\"")) {
				return false;
			}
		}
		if (n.children ().empty ()) {
			return append ("/>");
		}
		if (!append (">")) {
			return false;
		}
		for (auto const* c : n.children ()) {
			if (!node (*c)) {
				return false;
			}
		}
		return append ("</") && append (n.name ()) && append (">");
	}
};

// Takes ownership even on errors. A failure during flush or close is a
// failed save: the caller must keep both the old snapshot and capture log.
inline bool
write_and_close (XMLNode const& root, FILE* stream)
{
	auto close = [] (FILE* f) { std::fclose (f); };
	std::unique_ptr<FILE, decltype (close)> file (stream, close);
	if (!file) {
		return false;
	}
	const bool ok = Writer (file.get ()).write (root) &&
	                std::fflush (file.get ()) == 0 && !std::ferror (file.get ());
	return std::fclose (file.release ()) == 0 && ok;
}

inline bool
write_pending (XMLTree const& tree, std::string const& path)
{
	return tree.root () && !tree.compression () && path.find ('\0') == std::string::npos &&
	       write_and_close (*tree.root (), g_fopen (path.c_str (), "wb"));
}

} // namespace PendingXML
} // namespace ARDOUR
