// SPDX-License-Identifier: GPL-3.0-or-later
// Compare each LV2 descriptor with the expected URIs in the calling test.
#include <lv2/core/lv2.h>
#include <lv2/urid/urid.h>
#include <map>
#include <cstdlib>
#include <cstring>
#include <dlfcn.h>
#include <iostream>
#include <fstream>
#include <iterator>
#include <memory>
#include <string>

// This Calf release exposes these C++ helpers in its GNU/Linux libstdc++ ABI.
// Exercise them without linking the test outside bwrap or creating a GUI.
static bool resources (void* lib)
{
	using Preset = std::string (*) (bool, const std::string*);
	using Xml = char* (*) (const std::string&);
	const auto preset = reinterpret_cast<Preset> (dlsym (lib,
	    "_ZN12calf_plugins11preset_list19get_preset_filenameEbPKNSt7__cxx1112basic_stringIcSt11char_traitsIcESaIcEEE"));
	const auto xml = reinterpret_cast<Xml> (dlsym (lib,
	    "_ZN12calf_plugins12load_gui_xmlERKNSt7__cxx1112basic_stringIcSt11char_traitsIcESaIcEEE"));
	const std::string dir = "/package/lib/ardour9/LV2/calf.lv2/resources/";
	if (!preset || !xml || preset (true, nullptr) != dir + "presets.xml" || !std::ifstream (dir + "presets.xml"))
		return false;
	for (std::string name : {"gui/fluidsynth", "gui/vinyl"}) {
		std::ifstream in (dir + name + ".xml");
		std::string contents (std::istreambuf_iterator<char> (in), {});
		std::unique_ptr<char, decltype (&std::free)> data (xml (name), std::free);
		if (contents.empty () || !data || contents != data.get ()) return false;
	}
	return true;
}

int main (int argc, char** argv)
{
	const char* marker = std::getenv ("DAWLAB_CALF_TEST");
	if (!marker || std::strcmp (marker, "1")) return 2;
	auto lib = dlopen ("/package/lib/ardour9/LV2/calf.lv2/calf.so", RTLD_LOCAL | RTLD_NOW);
	if (!lib) {
		std::cerr << dlerror () << std::endl;
		return 1;
	}
	auto descriptor = reinterpret_cast<LV2_Descriptor_Function> (dlsym (lib, "lv2_descriptor"));
	if (!descriptor || argc != 2) return 1;
	if (!std::strcmp (argv[1], "candidate") && !resources (lib)) {
		std::cerr << "Calf resource lookup failed" << std::endl;
		return 1;
	}
	std::map<std::string, LV2_URID> ids;
	LV2_URID_Map mapper {&ids, [] (LV2_URID_Map_Handle handle, const char* uri) {
		auto& values = *static_cast<std::map<std::string, LV2_URID>*> (handle);
		return values.emplace (uri, values.size () + 1).first->second;
	}};
	const LV2_Feature feature {LV2_URID__map, &mapper};
	const LV2_Feature* features[] = {&feature, nullptr};
	for (unsigned i = 0; i < 256; ++i) {
		const auto* d = descriptor (i);
		if (!d) return dlclose (lib) == 0 ? 0 : 1;
		if (!d->URI || !d->instantiate || !d->connect_port || !d->run || !d->cleanup) return 1;
		const auto handle = d->instantiate (d, 48000, "/package/lib/ardour9/LV2/calf.lv2/", features);
		if (!handle) return 1;
		d->cleanup (handle);
		std::cout << d->URI << std::endl;
	}
	return 1;
}
