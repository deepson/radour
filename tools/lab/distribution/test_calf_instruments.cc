// SPDX-License-Identifier: GPL-3.0-or-later
// Probe only the explicitly mounted package. All sound stays in offline float buffers.
#include <lilv/lilv.h>
#include <lv2/atom/atom.h>
#include <lv2/atom/util.h>
#include <lv2/midi/midi.h>
#include <lv2/state/state.h>
#include <lv2/urid/urid.h>
#include <algorithm>
#include <array>
#include <cmath>
#include <cstring>
#include <fstream>
#include <iostream>
#include <iomanip>
#include <cstdlib>
#include <unistd.h>
#include <map>
#include <memory>
#include <stdexcept>
#include <string>
#include <vector>

using namespace std;

void check (bool ok, const string& msg)
{
	if (!ok) throw runtime_error (msg);
}

struct URIs {
	map<string, uint32_t> ids;
	static uint32_t map_uri (void* data, const char* uri) {
		auto& m = static_cast<URIs*> (data)->ids;
		return m.emplace (uri, m.size () + 1).first->second;
	}
	static const char* unmap_uri (void* data, uint32_t key) {
		for (const auto& pair : static_cast<URIs*> (data)->ids)
			if (pair.second == key) return pair.first.c_str ();
		return nullptr;
	}
	uint32_t operator() (const char* uri) { return map_uri (this, uri); }
	LV2_URID_Map mapper {this, map_uri};
	LV2_URID_Unmap unmapper {this, unmap_uri};
	LV2_Feature mapping {LV2_URID__map, &mapper}, unmapping {LV2_URID__unmap, &unmapper};
	const LV2_Feature* features[3] = {&mapping, &unmapping, nullptr};
};

constexpr uint32_t frames = 256;
constexpr char root[] = "/package/lib/ardour9/LV2/calf.lv2/";
constexpr char prefix[] = "http://calf.sourceforge.net/plugins/";

struct Port {
	string symbol;
	bool input, atom, audio;
	float value;
	array<float, frames> samples;
	vector<uint64_t> events;
};

struct Plugin {
	URIs uris;
	unique_ptr<LilvWorld, decltype (&lilv_world_free)> world {lilv_world_new (), lilv_world_free};
	const LilvPlugin* descriptor;
	vector<Port> ports;
	unique_ptr<LilvInstance, decltype (&lilv_instance_free)> instance {nullptr, lilv_instance_free};
	explicit Plugin (const string& name) {
		auto* w = world.get ();
		check (w, "cannot create Lilv world");
		lilv_world_load_all (w);
		auto* id = lilv_new_uri (w, (prefix + name).c_str ());
		descriptor = lilv_plugins_get_by_uri (lilv_world_get_all_plugins (w), id);
		lilv_node_free (id);
		check (descriptor, "missing " + name);
		const auto* binary = lilv_plugin_get_library_uri (descriptor);
		check (binary && lilv_node_is_uri (binary) && string (lilv_node_as_uri (binary)) ==
		       string ("file://") + root + "calf.so", "wrong DSP origin");
		instance.reset (lilv_plugin_instantiate (descriptor, 48000, uris.features));
		check (bool (instance), "cannot create " + name);
		const uint32_t count = lilv_plugin_get_num_ports (descriptor);
		check (count > 0 && count <= 128, "unexpected port count");
		ports.resize (count);
		vector<float> values (ports.size ());
		lilv_plugin_get_port_ranges_float (descriptor, nullptr, nullptr, values.data ());
		for (size_t i = 0; i < ports.size (); ++i) {
			auto& p = ports[i];
			const auto* lp = lilv_plugin_get_port_by_index (descriptor, i);
			check (lp, "missing port");
			auto is = [&] (const char* type) {
				auto* u = lilv_new_uri (w, type);
				bool r = lilv_port_is_a (descriptor, lp, u);
				lilv_node_free (u);
				return r;
			};
			p.symbol = lilv_node_as_string (lilv_port_get_symbol (descriptor, lp));
			p.input = is (LV2_CORE__InputPort);
			p.atom = is (LV2_ATOM__AtomPort);
			p.audio = is (LV2_CORE__AudioPort);
			p.value = isfinite (values[i]) ? values[i] : 0;
			void* data = &p.value;
			if (p.atom) {
				p.events.resize (4096);
				data = p.events.data ();
			} else if (p.audio) {
				data = p.samples.data ();
			} else check (is (LV2_CORE__ControlPort), "unexpected port");
			lilv_instance_connect_port (instance.get (), i, data);
		}
	}
	float& control (const string& name) {
		for (auto& p : ports) if (p.input && !p.atom && !p.audio && p.symbol == name) return p.value;
		throw runtime_error ("missing control " + name);
	}
	void block (int status = 0) {
		for (auto& p : ports) {
			if (p.audio) p.samples.fill (0);
			if (!p.atom) continue;
			auto* seq = reinterpret_cast<LV2_Atom_Sequence*> (p.events.data ());
			if (p.input) {
				*seq = {{sizeof (seq->body), uris (LV2_ATOM__Sequence)}, {0, 0}};
				if (status) {
					check (p.symbol == "midi_in", "wrong MIDI port");
					struct { LV2_Atom_Event event; uint8_t bytes[8]; } msg {};
					msg.event.body = {3, uris (LV2_MIDI__MidiEvent)};
					msg.bytes[0] = status;
					msg.bytes[1] = 60;
					msg.bytes[2] = status == 0x90 ? 80 : 0;
					check (lv2_atom_sequence_append_event (seq, p.events.size () * sizeof (uint64_t) - sizeof (LV2_Atom), &msg.event), "MIDI append");
				}
			} else {
				seq->atom = {uint32_t (p.events.size () * sizeof (uint64_t) - sizeof (LV2_Atom)), uris (LV2_ATOM__Chunk)};
			}
		}
		lilv_instance_run (instance.get (), frames);
	}
};

using Snapshot = unique_ptr<LilvState, decltype (&lilv_state_free)>;

// Calf persists the SF2 filename as atom:String, not an LV2 atom:Path.
static const void* configuration (void* data, uint32_t key, size_t* size, uint32_t* type, uint32_t* flags)
{
	auto& config = *static_cast<pair<URIs*, string>*> (data);
	const char* name = URIs::unmap_uri (config.first, key);
	if (!name) return nullptr;
	const char* value = nullptr;
	if (!strcmp (name, "urn:calf:soundfont")) value = config.second.c_str ();
	if (!strcmp (name, "urn:calf:preset_key_set")) value = "0";
	if (!value) return nullptr;
	*size = strlen (value) + 1;
	*type = (*config.first) (LV2_ATOM__String);
	*flags = LV2_STATE_IS_POD | LV2_STATE_IS_PORTABLE;
	return value;
}

static void load_bank (Plugin& p, const string& path)
{
	auto* instance = p.instance.get ();
	auto* iface = static_cast<const LV2_State_Interface*> (lilv_instance_get_extension_data (instance, LV2_STATE__interface));
	check (iface && iface->save && iface->restore, "missing LV2 State");
	pair<URIs*, string> config (&p.uris, path);
	auto status = iface->restore (lilv_instance_get_handle (instance), configuration, &config, 0, p.uris.features);
	check (status == LV2_STATE_SUCCESS, "restore failed");
}

static string save (Plugin& p)
{
	Snapshot s (lilv_state_new_from_instance (p.descriptor, p.instance.get (), &p.uris.mapper,
	                                         nullptr, nullptr, nullptr, nullptr, nullptr, nullptr, 0, p.uris.features),
	            lilv_state_free);
	check (s && lilv_state_get_num_properties (s.get ()) > 0, "empty state");
	char* ttl = lilv_state_to_string (p.world.get (), &p.uris.mapper, &p.uris.unmapper, s.get (), "urn:calf-test:state", nullptr);
	check (ttl, "cannot serialize");
	string result (ttl);
	lilv_free (ttl);
	return result;
}

static void reopen (Plugin& p, const string& text)
{
	Snapshot s (lilv_state_new_from_string (p.world.get (), &p.uris.mapper, text.c_str ()), lilv_state_free);
	check (s && lilv_node_equals (lilv_state_get_plugin_uri (s.get ()), lilv_plugin_get_uri (p.descriptor)), "wrong state");
	lilv_state_restore (s.get (), p.instance.get (), nullptr, nullptr, 0, p.uris.features);
}

static void render (Plugin& p, bool midi, const string& label)
{
	auto* instance = p.instance.get ();
	// Eight blocks of preroll, 64 of held note and 32 of release. Vinyl gets zero input.
	double before = 0, energy[2] {}, peak = 0, tail = 0;
	ofstream pcm;
	if (midi) pcm.open ("/work/" + label + ".raw", ios::binary);
	lilv_instance_activate (instance);
	for (int b = -8; b < 96; ++b) {
		p.block (midi && b == 0 ? 0x90 : midi && b == 64 ? 0x80 : 0);
		int channel = 0;
		for (auto& port : p.ports) {
			if (!port.audio || port.input) continue;
			check (channel < 2, "stereo expected");
			for (double v : port.samples) {
				check (isfinite (v), "non-finite sample");
				peak = max (peak, abs (v));
				if (b < 0) before += v * v;
				else if (b < 64) energy[channel] += v * v;
				else if (b >= 88) tail += v * v;
			}
			if (midi) pcm.write (reinterpret_cast<const char*> (port.samples.data ()), frames * sizeof (float));
			++channel;
		}
		check (channel == 2, "stereo missing");
	}
	lilv_instance_deactivate (instance);
	if (midi) {
		pcm.close ();
		check (bool (pcm), "cannot save PCM");
	}
	cout << "PCM\t" << label << '\t' << sqrt (before / (frames * 16)) << '\t' << sqrt (energy[0] / (frames * 64))
	     << '\t' << sqrt (energy[1] / (frames * 64)) << '\t' << sqrt (tail / (frames * 16)) << '\t' << peak << endl;
}

static const char* banks[] = {"Hum", "Motor", "Noise", "Crackle", "Crinkle", "Rumble", "Static"};

int main (int argc, char** argv) try {
	check (argc == 2 && getenv ("DAWLAB_CALF_TEST") && access ("/probe", X_OK) == 0 &&
	       getenv ("LV2_PATH") && !strcmp (getenv ("LV2_PATH"), "/package/lib/ardour9/LV2"),
	       "run through test_calf_instruments.py");
	string phase = argv[1];
	cout << setprecision (12);
	if (phase == "vinyl") {
		for (int n = -1; n < 7; ++n) {
			Plugin p ("Vinyl");
			for (int i = 0; i < 7; ++i) p.control ("active" + to_string (i)) = 0;
			if (n >= 0) {
				p.control ("gain" + to_string (n)) = .25;
				p.control ("active" + to_string (n)) = 1;
			}
			render (p, false, "vinyl" + to_string (n));
		}
		return 0;
	}
	check (phase == "create" || phase == "reopen" || phase == "masked", "invalid phase");
	if (phase == "create") {
		Plugin p ("Fluidsynth");
		render (p, true, "default");
	}
	for (string bank : banks) {
		Plugin p ("Fluidsynth");
		p.control ("master") = .25;
		p.control ("reverb") = 0;
		p.control ("chorus") = 0;
		string file = "/work/" + bank + ".ttl";
		if (phase == "create") {
			load_bank (p, root + string ("resources/sf2/") + bank + ".sf2");
		} else {
			ifstream ttl (file);
			reopen (p, string (istreambuf_iterator<char> (ttl), {}));
		}
		render (p, true, phase + "-" + bank);
		if (phase == "create") {
			ofstream out (file);
			out << save (p);
			out.close ();
			check (bool (out), "state write failed");
		}
	}
	return 0;
} catch (const exception& e) {
	cerr << "CALF: " << e.what () << endl;
	return 1;
}
