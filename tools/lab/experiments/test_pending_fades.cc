// SPDX-License-Identifier: GPL-2.0-or-later
// Standalone PBD test. Like test_pending.cc, takes one private scratch folder.
// Exercise the typed writer independently from the real-session round trip.
#include "session_pending.h"

#include <fstream>
#include <iostream>
#include <iterator>
#include <stdexcept>

namespace {

using namespace ARDOUR::PendingXML;

void require (bool ok, char const* message)
{
	if (!ok) throw std::runtime_error (message);
}

std::string bytes (std::string const& path)
{
	std::ifstream f (path, std::ios::binary);
	require (bool (f), "unreadable XML");
	return std::string (std::istreambuf_iterator<char> (f), {});
}

struct Clip {
	unsigned id;
	bool compact = true;
	Fades curves {};

	XMLNode& prefix () const
	{
		auto* r = new XMLNode ("Region");
		r->set_property ("id", std::to_string (id));
		r->add_child ("Extra")->add_content ("Пример <&>\r");
		r->add_child ("Envelope")->set_property ("default", "yes");
		return *r;
	}

	XMLNode& get_state () const
	{
		static char const* names[] = {"FadeIn", "InverseFadeIn", "FadeOut", "InverseFadeOut"};
		XMLNode& n = prefix ();
		for (size_t i = 0; i < curves.size (); ++i) {
			auto* list = n.add_child (names[i])->add_child ("AutomationList");
			for (auto const& p : curves[i].properties) list->set_property (p.name.c_str (), p.value);
			list->add_child ("events")->add_content (curves[i].events);
		}
		return n;
	}
};

// The same overload point as the private AudioRegion implementation. Supply
// independent, already formatted current values, including changing IDs.
XMLNode& region_state (Clip& clip, std::optional<Fades>& tail)
{
	if (!clip.compact) return clip.get_state ();
	tail = clip.curves;
	return clip.prefix ();
}

Clip fixture (unsigned id)
{
	Clip c {id};
	for (size_t i = 0; i < c.curves.size (); ++i) {
		auto& f = c.curves[i];
		f.properties = {{{"automation-id", i < 2 ? "fadein" : "fadeout"},
		                 {"id", std::to_string (id * 4 + i)},
		                 {"interpolation-style", id % 2 ? "Linear" : "Curved"},
		                 {"time-domain", id % 3 ? "AudioTime" : "BeatTime"},
		                 {"state", id % 5 ? "Off" : "Touch"}}};
		f.events = std::string (901, '0' + i) + "\na0 -0\na1 0.50000000000000011\n";
	}
	return c;
}

void round_trip (std::string const& path)
{
	XMLTree original, compact;
	auto* a = original.set_root (new XMLNode ("Playlist"));
	auto* b = compact.set_root (new XMLNode ("Playlist"));
	Regions parts;
	{
		std::vector<Clip> input;
		for (unsigned id = 0; id < 513; ++id) {
			auto c = fixture (id);
			c.compact = id % 11 != 0;
			if (id % 17 == 1) {
				auto& f = c.curves[id % 4];
				f.properties[id % 5].value += "\r\n\t\"Канал<&>";
				f.events += "\r\n\t\"Кривая<&>";
			}
			if (id % 13 == 3) {
				const size_t lengths[] = {255, 256, 4096, 4097, 32769};
				c.curves[id % 4].events.resize (lengths[id % 5], 'z');
			}
			a->add_child_nocopy (c.get_state ());
			input.push_back (std::move (c));
		}
		std::vector<Clip*> clips;
		for (auto& clip : input) clips.push_back (&clip);
		parts.collect (*b, clips);
	}
	for (auto* parent : {a, b}) parent->add_child ("AfterRegions");
	const std::string plain = path + "/plain-fades.xml";
	const std::string fast = path + "/compact-fades.xml";
	require (write_pending (original, plain), "ordinary write failed");
	require (write_pending (compact, fast, &parts), "compact write failed");
	require (bytes (plain) == bytes (fast), "changed region bytes");
	XMLTree loaded;
	require (loaded.read (fast) && *loaded.root () == *a, "reopen mismatch");
}

void rejected (std::string const& path)
{
	for (unsigned i = 0; i < 6; ++i) {
		XMLTree tree;
		auto* parent = tree.set_root (new XMLNode ("Playlist"));
		auto before = fixture (1);
		before.curves[0].events.assign (32769, 'x');
		auto bad = fixture (2);
		auto& f = bad.curves[3];
		switch (i) {
		case 0: f.events.clear (); break;
		case 1: f.events.back () = '\0'; break;
		case 2: f.events.back () = '\1'; break;
		case 3: f.events += "\xED\xA0\x80"; break;
		case 4: f.properties[0].name = "broken name"; break;
		case 5: f.properties[1].value += '\1'; break;
		}
		Regions parts;
		parts.collect (*parent, std::vector<Clip*> {&before, &bad, &before});
		require (!write_pending (tree, path + "/invalid-fades.tmp", &parts), "invalid tail accepted");
	}
}

} // namespace

int main (int argc, char** argv)
{
	require (argc == 2, "expected scratch directory");
	round_trip (argv[1]);
	rejected (argv[1]);
	std::cout << "513 regions matched, 6 invalid fade fragments rejected\n";
}
