// SPDX-License-Identifier: GPL-2.0-or-later
// Standalone libpbd regression. From the repository root on Linux:
// d=$(mktemp -d)
// src="libs/pbd/xml++.cc libs/pbd/utf8_utils.cc tools/lab/experiments/test_xml_text.cc"
// g++ -std=c++17 -g -fsanitize=address,undefined -Ilibs/pbd $src $(pkg-config --cflags --libs glibmm-2.4 libxml-2.0) -o "$d/test"
// ASAN_OPTIONS=detect_leaks=1 "$d/test"

#include "pbd/xml++.h"

#include <iostream>
#include <stdexcept>
#include <string>

static void
require (bool condition, const char* message)
{
	if (!condition) {
		throw std::runtime_error (message);
	}
}

static void
test_text ()
{
	XMLTree tree;
	auto*   root = tree.set_root (new XMLNode ("Session"));
	auto*   part = root->add_child ("events");
	std::string const name (63, 'n');
	std::string const before = "a0 0.1\n<&amp;\t\r\nПривет ";
	std::string const after = " \"take\" '2' & <end>";
	require (!part->add_content (""), "empty text added");
	part->add_content (before);
	part->add_content ("]]");
	part->add_content (">");
	part->add_child ("marker")->set_property ("note", after);
	part->add_child (name.c_str ())->set_content (after);

	// A temporary XPath document must preserve the individual input
	// nodes. Parsing the serialized bytes will instead combine runs.
	auto hits = tree.find ("//events/text()", root);
	require (hits->size () == 4, "adjacent XPath text nodes merged");
	require (hits->at (0)->name ().empty () && hits->at (0)->content () == before, "anonymous text changed");
	require (hits->at (1)->content () == "]]" && hits->at (2)->content () == ">", "text order changed");
	require (hits->at (3)->name () == name && hits->at (3)->content () == after, "named text changed");
	auto elements = tree.find ("//events", root);
	require (elements->size () == 1 && *elements->front () == *part, "mixed content changed");
	require (elements->front ()->children ().back ()->name () == name, "nested text name changed");
	auto notes = tree.find ("//marker/@note", root);
	require (notes->size () == 1 && notes->front ()->attribute_value () == after, "temporary attribute changed");

	std::string const xml = tree.write_buffer ();
	XMLTree parsed;
	require (parsed.read_buffer (xml.c_str (), true), "unreadable XML");
	auto values = parsed.find ("//events/text()");
	require (values->size () == 2, "wrong mixed content");
	require (values->front ()->content () == before + "]]>" && values->back ()->content () == after, "escaping changed");
	auto attrs = parsed.find ("//marker/@note");
	require (attrs->size () == 1 && attrs->front ()->attribute_value () == after, "attribute changed");
	require (parsed.write_buffer () == xml, "round-trip changed the XML");
	require (tree.write_buffer () == xml, "second write changed the XML");
}

int
main ()
{
	try {
		// All temporary documents must be released before leak checking.
		for (int i = 0; i < 32; ++i) {
			test_text ();
		}
	} catch (std::exception const& e) {
		std::cerr << e.what () << '\n';
		return 1;
	}
	return 0;
}
