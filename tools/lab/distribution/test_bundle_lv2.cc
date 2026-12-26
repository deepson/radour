// SPDX-License-Identifier: GPL-3.0-or-later
// Headless integration test. Run only on the newly staged, local bundles.
#include <lilv/lilv.h>
#include <lv2/atom/atom.h>
#include <lv2/ui/ui.h>
#include <lv2/urid/urid.h>
#include <dlfcn.h>
#include <cmath>
#include <filesystem>
#include <iostream>
#include <map>
#include <set>
#include <stdexcept>
#include <string>
#include <vector>

namespace fs = std::filesystem;
using namespace std;

static void check (bool ok, const string& error)
{
	if (!ok) {
		throw runtime_error (error);
	}
}

static string local_path (const LilvNode* uri, const string& root)
{
	char* path = lilv_node_get_path (uri, nullptr);
	check (path, "missing local path");
	const string absolute = fs::canonical (path);
	lilv_free (path);
	check (absolute.find (root + "/") == 0, "external plugin resource: " + absolute);
	return absolute;
}

static set<string> descriptors (const string& path, bool ui)
{
	void* module = dlopen (path.c_str (), RTLD_NOW | RTLD_LOCAL);
	if (!module) {
		throw runtime_error (dlerror ());
	}
	set<string> result;
	if (ui) {
		auto at = reinterpret_cast<LV2UI_DescriptorFunction> (dlsym (module, "lv2ui_descriptor"));
		check (at, "no UI descriptor in " + path);
		for (unsigned i = 0; const auto* d = at (i); ++i) {
			result.insert (d->URI);
		}
	} else {
		using Entry = const LV2_Descriptor* (*) (uint32_t);
		auto at = reinterpret_cast<Entry> (dlsym (module, "lv2_descriptor"));
		check (at, "no DSP descriptor in " + path);
		for (unsigned i = 0; const auto* d = at (i); ++i) {
			result.insert (d->URI);
		}
	}
	dlclose (module);
	return result;
}

static LV2_URID map_uri (LV2_URID_Map_Handle handle, const char* uri)
{
	auto& ids = *static_cast<map<string, LV2_URID>*> (handle);
	return ids.emplace (uri, ids.size () + 1).first->second;
}

// Drive 750 Hz through a real instance at two gain settings. Compare settled
// output with the known input, so silence and unintended pass-through fail.
static void process (LilvWorld* world, const LilvPlugin* plugin, const string& symbol, float half)
{
	constexpr size_t frames = 256;
	const unsigned count = lilv_plugin_get_num_ports (plugin);
	map<string, LV2_URID> ids;
	LV2_URID_Map mapping {&ids, map_uri};
	const LV2_Feature feature {LV2_URID__map, &mapping};
	const LV2_Feature* features[] = {&feature, nullptr};
	auto* instance = lilv_plugin_instantiate (plugin, 48000, features);
	check (instance, "instantiate: " + symbol);
	auto* input = lilv_new_uri (world, LV2_CORE__InputPort);
	auto* audio = lilv_new_uri (world, LV2_CORE__AudioPort);
	auto* atom = lilv_new_uri (world, LV2_ATOM__AtomPort);
	auto* control = lilv_new_uri (world, LV2_CORE__ControlPort);
	vector<float> values (count);
	vector<vector<float>> channels (count);
	vector<vector<uint64_t>> events (count);
	vector<unsigned> inputs, outputs, receivers, senders;
	lilv_plugin_get_port_ranges_float (plugin, nullptr, nullptr, values.data ());
	unsigned gain = count;
	vector<unsigned> banks;
	const bool vinyl = symbol == "active0";
	for (unsigned i = 0; i < count; ++i) {
		const auto* port = lilv_plugin_get_port_by_index (plugin, i);
		const bool in = lilv_port_is_a (plugin, port, input);
		if (lilv_port_is_a (plugin, port, audio)) {
			(in ? inputs : outputs).push_back (i);
			channels[i].resize (frames);
			lilv_instance_connect_port (instance, i, channels[i].data ());
		} else if (lilv_port_is_a (plugin, port, atom)) {
			(in ? receivers : senders).push_back (i);
			events[i].resize (16384); // > EQ10Q's declared minimum of 73000 bytes
			lilv_instance_connect_port (instance, i, events[i].data ());
		} else {
			check (lilv_port_is_a (plugin, port, control), "unknown port");
			if (!isfinite (values[i])) {
				values[i] = 0;
			}
			const string name = lilv_node_as_string (lilv_port_get_symbol (plugin, port));
			if (in && vinyl && name.find ("active") == 0) {
				banks.push_back (i);
			}
			if (in && symbol == name) {
				gain = i;
			}
			lilv_instance_connect_port (instance, i, &values[i]);
		}
	}
	check (gain < count && !inputs.empty () && !outputs.empty (), "bad ports: " + symbol);
	lilv_instance_activate (instance);
	const auto sequence = map_uri (&ids, LV2_ATOM__Sequence);
	const auto chunk = map_uri (&ids, LV2_ATOM__Chunk);
	for (int step = 0; step < 2; ++step) {
		if (step) {
			values[gain] = half;
			for (auto i : banks) {
				values[i] = 1;
			}
		}
		double energy = 0;
		for (int block = 0; block < 64; ++block) {
			for (auto i : receivers) {
				auto* seq = reinterpret_cast<LV2_Atom_Sequence*> (events[i].data ());
				*seq = {{sizeof (LV2_Atom_Sequence_Body), sequence}, {0, 0}};
			}
			for (auto i : senders) {
				auto* header = reinterpret_cast<LV2_Atom*> (events[i].data ());
				*header = {static_cast<uint32_t> (events[i].size () * 8 - sizeof (*header)), chunk};
			}
			for (auto i : inputs) {
				for (size_t t = 0; t < frames; ++t) {
					channels[i][t] = vinyl ? 0 : 0.125 * sin (2 * acos (-1.) * t / 64.);
				}
			}
			lilv_instance_run (instance, frames);
			for (auto i : outputs) {
				for (float sample : channels[i]) {
					check (isfinite (sample), "nonfinite sample");
					if (block >= 60) {
						energy += sample * sample;
					}
				}
			}
		}
		const double ratio = sqrt (energy / (4 * frames * outputs.size ()) * 2) / 0.125;
		if (vinyl) {
			cout << "Calf Vinyl: banks=" << banks.size () << " enabled=" << step << " energy=" << energy << endl;
			check (banks.size () == 7 && (step ? energy > 1e-10 : energy < 1e-12), "soundfont response");
			continue;
		}
		cout << lilv_node_as_uri (lilv_plugin_get_uri (plugin)) << " " << symbol << "=" << values[gain]
		     << " rms_ratio=" << ratio << endl;
		check (abs (ratio - (step ? 0.5 : 1.0)) < 0.005, "wrong DSP gain");
	}
	lilv_instance_deactivate (instance);
	lilv_instance_free (instance);
	for (auto* node : {input, audio, atom, control}) {
		lilv_node_free (node);
	}
}

int main (int argc, char** argv)
try {
	check ((argc == 3 || argc == 4) && getenv ("LV2_PATH"), "usage: LV2_PATH=... probe PLUGINS UIS");
	const string root = fs::canonical (getenv ("LV2_PATH"));
	LilvWorld* world = lilv_world_new ();
	lilv_world_load_all (world);
	const auto* plugins = lilv_world_get_all_plugins (world);
	check (lilv_plugins_size (plugins) == stoul (argv[1]), "unexpected plugin count");
	map<string, set<string>> loaded;
	unsigned ui_count = 0;
	auto verify = [&] (const LilvNode* binary, const LilvNode* uri, bool is_ui) {
		const auto path = local_path (binary, root);
		if (!loaded.count (path)) {
			loaded[path] = descriptors (path, is_ui);
		}
		const string id = lilv_node_as_uri (uri);
		check (loaded[path].count (id), "missing descriptor: " + id);
	};
	LILV_FOREACH (plugins, it, plugins) {
		const LilvPlugin* p = lilv_plugins_get (plugins, it);
		local_path (lilv_plugin_get_bundle_uri (p), root);
		verify (lilv_plugin_get_library_uri (p), lilv_plugin_get_uri (p), false);
		LilvUIs* views = lilv_plugin_get_uis (p);
		LILV_FOREACH (uis, u, views) {
			const auto* ui = lilv_uis_get (views, u);
			verify (lilv_ui_get_binary_uri (ui), lilv_ui_get_uri (ui), true);
			++ui_count;
		}
		lilv_uis_free (views);
	}
	check (ui_count == stoul (argv[2]), "unexpected UI count");
	cout << "Lilv: " << lilv_plugins_size (plugins) << " DSP, " << ui_count << " UI, " << loaded.size () << " libraries" << endl;
	auto test = [&] (const char* uri, const char* symbol, float half) {
		auto* node = lilv_new_uri (world, uri);
		const auto* plugin = lilv_plugins_get_by_uri (plugins, node);
		check (plugin, uri);
		process (world, plugin, symbol, half);
		lilv_node_free (node);
	};
	test ("http://lsp-plug.in/plugins/lv2/comp_delay_mono", "g_out", 0.5f);
	if (fs::exists (root + "/calf.lv2")) {
		test ("http://calf.sourceforge.net/plugins/StereoTools", "level_out", 0.5f);
	}
	if (fs::exists (root + "/sapistaEQv2.lv2")) {
		test ("http://eq10q.sourceforge.net/eq/eq10qm", "output_gain", -6.0206f);
	}
	if (argc == 4 && string (argv[3]) == "--vinyl") {
		test ("http://calf.sourceforge.net/plugins/Vinyl", "active0", 1.0f);
	}
	lilv_world_free (world);
	return 0;
} catch (const exception& error) {
	cerr << error.what () << endl;
	return 1;
}
