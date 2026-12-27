// SPDX-License-Identifier: GPL-2.0-or-later
#include "session_pending.h"
#include <cerrno>
#include <cstdio>
#include <fstream>
#include <iostream>
#include <iterator>
#include <vector>
#include <random>
#include <stdexcept>
#include <string>

using namespace ARDOUR::PendingXML;
using namespace std;

static void
require (bool ok, const char* message)
{
	if (!ok) {
		throw runtime_error (message);
	}
}

static string
read_bytes (string const& path)
{
	ifstream f (path, ios::binary);
	require (bool (f), "read failed");
	return string (istreambuf_iterator<char> (f), istreambuf_iterator<char> ());
}

static void
same_state (XMLTree& tree, string const& dest)
{
	const string original = dest + "/original.xml";
	const string streamed = dest + "/дубль & №1.tmp";
	require (tree.write (original), "DOM write failed");
	require (write_pending (tree, streamed), "Compact write failed");
	XMLTree a, b;
	require (a.read (original), "Unreadable DOM output");
	require (b.read (streamed), "Unreadable compact output");
	require (*a.root () == *b.root (), "Round-trip mismatch");
}

struct TestRegion {
	size_t id;
	bool valid = true;

	XMLNode& get_state () const {
		auto* r = new XMLNode (valid ? "Region" : "not an element");
		r->set_property ("id", to_string (id));
		r->set_property ("name", "Канал & < >\n\t");
		r->add_child ("Envelope")->add_content (to_string (id) + " 0.75\r\n");
		return *r;
	}
};

static void
test_regions (string const& dest)
{
	XMLTree a, b;
	a.set_root (new XMLNode ("Session"));
	b.set_root (new XMLNode ("Session"));
	Regions blocks;
	for (size_t count : {0, 1, 127, 128, 4096}) {
		auto* parent = a.root ()->add_child ("Playlist");
		auto* packed = b.root ()->add_child ("Playlist");
		std::vector<std::unique_ptr<TestRegion>> clips;
		for (size_t k = 0; k < count; ++k) {
			clips.emplace_back (new TestRegion {k});
			parent->add_child_nocopy (clips.back ()->get_state ());
		}
		blocks.collect (*packed, clips);
		if (count % 2 == 0) {
			parent->add_child ("Extra")->add_content ("keep after regions");
			packed->add_child ("Extra")->add_content ("keep after regions");
		}
	}

	const string plain = dest + "/plain.xml";
	const string fast = dest + "/blocks.xml";
	require (write_pending (a, plain), "ordinary write failed");
	require (write_pending (b, fast, &blocks), "region write failed");
	require (read_bytes (plain) == read_bytes (fast), "regions changed serialized bytes");
	const string rejected = dest + "/rejected.tmp";
	require (!write_pending (a, rejected, &blocks), "unconsumed region data accepted");

	TestRegion bad {7, false};
	Regions invalid;
	invalid.collect (*b.root (), std::vector<TestRegion*> {&bad});
	require (!write_pending (b, rejected, &invalid), "malformed region data accepted");
}

struct TextRegion {
	string text;
	bool mirror = false;

	XMLNode& get_state () const {
		auto* r = new XMLNode ("Region");
		r->add_child ("events")->add_content (text);
		if (mirror) {
			// A valid text node may still need escaping in an attribute.
			r->add_child ("Extra")->set_property ("value", text);
		}
		return *r;
	}
};

static void
test_repeated_text (string const& dest)
{
	XMLTree a, b;
	auto* plain = a.set_root (new XMLNode ("Playlist"));
	auto* packed = b.set_root (new XMLNode ("Playlist"));
	Regions blocks;
	{
		vector<TextRegion> input;
		for (size_t length : {255, 256, 257, 4095, 4096, 4097}) {
			// Four recurring fades, a changed suffix and repeated escapes.
			// Exercise replacement and cross several output chunks.
			auto add = [&] (string const& tail) {
				input.push_back ({string (length - tail.size (), 'x') + tail, true});
			};
			for (int i = 0; i < 5; ++i) {
				add ("0.01\n");
				add ("0.02\n");
				add ("Фейд\t\"🌿\n");
				add ("0.04\n");
			}
			add ("0.05\n");
			add ("\r\n<&>]]>");
			add ("\r\n<&>]]>");
		}
		vector<TextRegion*> rows;
		for (auto& r : input) {
			plain->add_child_nocopy (r.get_state ());
			rows.push_back (&r);
		}
		blocks.collect (*packed, rows);
	}
	const string expected = dest + "/plain-text.xml";
	const string actual = dest + "/packed-text.xml";
	require (write_pending (a, expected), "plain text write failed");
	require (write_pending (b, actual, &blocks), "packed text write failed");
	require (read_bytes (expected) == read_bytes (actual), "repeated text changed XML bytes");
	XMLTree reopened;
	require (reopened.read (actual) && reopened.root () && *reopened.root () == *plain, "repeated text did not round-trip");
}

static void
test_property_lookup ()
{
	XMLNode node ("Region");
	for (unsigned i = 0; i != 48; ++i) {
		auto key = "source-" + to_string (i);
		require (node.set_property (key.c_str (), i), "insert failed");
	}
	auto const& fixed = node;
	for (unsigned i = 0; i != 48; ++i) {
		auto key = "source-" + to_string (i);
		auto* prop = node.properties ().at (i);
		require (prop->name () == key && prop->value () == to_string (i), "incorrect initial value");
		require (prop == node.property (key) && prop == node.property (key.c_str ()) &&
		         prop == fixed.property (key) && prop == fixed.property (key.c_str ()), "inconsistent lookup");
		require (node.set_property (key.c_str (), "изменено"), "replacement failed");
		require (prop == node.properties ().at (i) && prop->value () == "изменено", "changed order or identity");
	}
	string suffix = string ("source-1") + '\0' + "ignored";
	require (!node.property (suffix) && !fixed.property (suffix) &&
	         node.property (suffix.c_str ()) == node.properties ().at (1), "truncated string key");
	require (node.properties ().size () == 48 && !fixed.property ("source-") && !node.property ("source-48"),
	         "duplicate or partial match");
}

static void
test_values (string const& dest)
{
	XMLTree tree;
	auto root = tree.set_root (new XMLNode ("Session"));
	auto m = root->add_child ("Любимый-плагин");
	m->set_property ("parameters", "Üñïçódé &quot; \n \t \r \r\n / < > \" ' 🙃");
	m->set_property ("роль", "Тихий диктор");
	m->set_property ("empty", "");
	m->set_property ("xml:lang", "ru");
	m->set_property ("xml:space", "preserve");
	m->add_content ("  \r\n &amp; &lt;&gt; \t 😀 Кино ‘ ’ \r ]]>\n  ");
	m->add_child ("Automation");
	m->add_content ("   tail  ");
	auto lv2 = root->add_child ("Processor");
	lv2->set_property ("type", "lv2");
	lv2->set_property ("uri", "http://example.test/панорама?one=1&two=2");
	lv2->add_child ("state")->add_content ("<chunk values=\"&lt; &amp; &gt;\"/>\n");
	auto vst = root->add_child ("VST3");
	vst->add_child ("chunk")->add_content (string (500000, 'A') + "==");
	auto dub = root->add_child ("Extra")->add_child ("DAWLabSubtitles");
	dub->set_property ("pattern", "^(Ирина|Денис)\\s+<.*>$");
	dub->add_child ("Chunk")->add_content ("QXJkb3Vy");
	dub->add_child ("Chunk")->add_content ("0KLQtdGB0YI=");
	root->add_child ("Blank")->add_content ("  \t\r\n   ");
	root->add_child ("Empty")->add_content ("");
	root->add_child ("Adjacent")->add_content ("\n");
	root->child ("Adjacent")->add_content (" б ");
	same_state (tree, dest);

	// PBD imports comments and CDATA through its content-node abstraction.
	XMLTree parsed;
	require (parsed.read_buffer ("<Session><!-- Hello &amp; --><Text>a<![CDATA[<whatever>]]>b</Text>after <Plugin id='0x0000'/><Plugin>  </Plugin></Session>"), "Invalid comment fixture");
	same_state (parsed, dest);

	mt19937 rng (42);
	const string symbols[] = {" ", "&", "\t", "\r", "\n", ">", "<", "a", "Щ", "🌿", "é", "漢", "'", "\"", "&#10;", "]]>", "&amp;"};
	for (int i = 0; i < 500; ++i) {
		string s;
		for (int j = 0; j < 80; ++j) {
			s += symbols[rng () % 17];
		}
		auto* item = root->add_child ("Plugin");
		item->set_property ("blob", s);
		item->add_content (s);
	}
	same_state (tree, dest);
	for (int n : {32760, 32767, 32768, 32769, 65535, 65536, 65537}) {
		auto* node = root->add_child ("Long");
		node->set_property ("long", string (n, 'a') + "&😀<>");
		node->add_content (string (n, 'b') + "\r\n<&>");
	}
	same_state (tree, dest);
}

static void
test_rejection (string const& dest)
{
	XMLTree tree;
	const string out = dest + "/invalid.tmp";
	require (!write_pending (tree, out), "Missing root accepted");
	auto* root = tree.set_root (new XMLNode ("Session"));
	require (!write_pending (tree, dest), "Directory accepted as output");
	require (!write_pending (tree, dest + "/absent/out"), "Nonexistent parent accepted");
	auto* node = root->add_child ("Plugin");
	auto* text = node->add_content ("ok");
	const string invalid[] = {string ("a\0b", 3), "\x01", "\x0b", "\x1f", "\xe2\x82", "\xc0\xaf",
	                          "\xed\xa0\x80", "\xef\xbf\xbe", "\xef\xbf\xbf", "\xf4\x90\x80\x80"};
	for (auto const& s : invalid) {
		text->set_content (s);
		require (!write_pending (tree, out), "Invalid XML content accepted");
		// Corrupt the suffix of a repeated record after crossing a chunk
		// boundary. The earlier, complete chunks must not be published.
		for (size_t length : {256, 4096}) {
			XMLTree packed;
			packed.set_root (new XMLNode ("Playlist"));
			TextRegion valid {string (length, 'x')};
			TextRegion bad {string (length - s.size (), 'x') + s};
			vector<TextRegion*> rows (128, &valid);
			rows.push_back (&bad);
			Regions blocks;
			blocks.collect (*packed.root (), rows);
			require (!write_pending (packed, out, &blocks), "Invalid repeated region text accepted");
			require (read_bytes (out).empty (), "invalid fragment wrote partial XML");
		}
	}
	text->set_content ("valid");
	node->set_property ("test", "ok");
	for (auto const& s : invalid) {
		node->property ("test")->set_value (s);
		require (!write_pending (tree, out), "Invalid XML attribute accepted");
	}
	node->property ("test")->set_value ("ok");
	node->add_child ("bad name");
	require (!write_pending (tree, out), "Invalid XML element accepted");
}

#ifdef __GLIBC__
struct Sink {
	int fault;
	int closed = 0;
	size_t written = 0;
};

static ssize_t
store (void* ptr, const char*, size_t n)
{
	auto* s = static_cast<Sink*> (ptr);
	if (s->fault == 1 || (s->fault == 2 && s->written >= 32768)) {
		errno = ENOSPC;
		return 0;
	}
	if (s->fault == 3) {
		errno = EIO;
		return n / 2;
	}
	s->written += n;
	return n;
}

static int
close_file (void* ptr)
{
	auto* s = static_cast<Sink*> (ptr);
	++s->closed;
	if (s->fault == 4) {
		errno = EIO;
		return -1;
	}
	return 0;
}

static void
check_sink (XMLNode const& root, Regions const* blocks, int fault)
{
	Sink sink {fault};
	cookie_io_functions_t callbacks {};
	callbacks.write = &store;
	callbacks.close = &close_file;
	auto* stream = fopencookie (&sink, "wb", callbacks);
	require (stream, "Failed to create test sink");
	require (write_and_close (root, stream, blocks) == (fault == 0), "Incorrect write result");
	require (sink.closed == 1, "Stream not closed exactly once");
}

static void
test_failures ()
{
	XMLNode playlist ("Playlist");
	Regions blocks;
	TextRegion repeated {string (4095, 'x') + "\n"};
	blocks.collect (playlist, vector<TextRegion*> (24, &repeated));
	for (int fault : {0, 1, 2, 3, 4}) {
		XMLNode root ("Session");
		root.add_content (string (fault == 1 ? 12 : 80000, 'A'));
		check_sink (root, nullptr, fault);
		check_sink (playlist, &blocks, fault);
	}
}
#endif

int
main (int argc, char** argv)
{
	if (argc != 2 && argc != 3) {
		return 2;
	}
	string dest = argv[1];
	test_property_lookup ();
	test_values (dest);
	test_regions (dest);
	test_repeated_text (dest);
	test_rejection (dest);
#ifdef __GLIBC__
	test_failures ();
#endif
	if (argc == 3) {
		XMLTree tree;
		require (tree.read (argv[2]), "Invalid large fixture");
		same_state (tree, dest);
	}
	cout << "PASS  XML comparison, invalid data and stream failures" << endl;
}
