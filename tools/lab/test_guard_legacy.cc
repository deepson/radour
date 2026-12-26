// SPDX-License-Identifier: GPL-3.0-or-later
// Private headless driver for a prebuilt Linux libardour with PluginGuard.
#include <cstdlib>
#include <filesystem>
#include <iostream>

#include "ardour/ardour.h"
#include "ardour/audio_track.h"
#include "ardour/audioengine.h"
#include "ardour/audioregion.h"
#include "ardour/io_plug.h"
#include "ardour/linux_vst_support.h"
#include "ardour/playlist.h"
#include "ardour/plugin_insert.h"
#include "ardour/plugin_manager.h"
#include "ardour/rc_configuration.h"
#include "ardour/region_factory.h"
#include "ardour/region_fx_plugin.h"
#include "ardour/session.h"
#include "ardour/sndfilesource.h"
#include "ardour/source_factory.h"
#include "ardour/vestige/vestige.h"
#include "test_ui.h"

// Preserve the Waf ABI in the headers above. No dummy_lxvst.cc here.
// Only provide the three UI functions that the headless driver must define.
#undef NDEBUG
#include <cassert>
int vstfx_init (void*) { return 0; }
void vstfx_destroy_editor (VSTState*) {}
void vstfx_exit () {}

using namespace ARDOUR;
using namespace Temporal;
using std::make_shared;
using std::string;

static string const directory = "/test/Voice";
static string const uid = std::to_string (CCONST ('L', 'G', 'p', '1'));
static string const labels[] = {"Голос & «Lead»", "Дубль <2>"};
static float const values[] = {0.25f, 0.75f};

static PluginPtr
gain (Session& s, PluginInfoPtr const& descriptor, float value)
{
	auto plugin = descriptor->load (s);
	assert (plugin && plugin->unique_id () == uid && plugin->parameter_count () == 1);
	std::unique_ptr<XMLNode> state (&plugin->get_state ());
	auto params = state->child ("parameters");
	assert (params);
	params->set_property ("param-0", value);
	assert (plugin->set_state (*state, PBD::Stateful::current_state_version) == 0);
	assert (plugin->get_parameter (0) == value);
	return plugin;
}

static void
presets (Session& s, PluginInfoPtr const& descriptor, string const& phase)
{
	bool const blocked = phase == "presets-blocked";
	bool const missing = phase == "presets-missing";
	bool const allowed = phase == "presets-allowed";
	if (blocked) {
		assert (!descriptor->load (s)); // Same process, same descriptor, same policy.
	}
	if (missing) {
		// The module existed at discovery time. Only this fixture is moved.
		std::filesystem::rename (descriptor->path, "/test/held-gain.so");
		assert (!std::filesystem::exists (descriptor->path));
	}

	auto check_users = [] (std::vector<Plugin::PresetRecord> const& list, size_t offset) {
		assert (list.size () == offset + 2);
		for (size_t i = 0; i < 2; ++i) {
			auto const& r = list[offset + i];
			assert (r.valid && r.user && r.label == labels[i]);
			assert (r.uri.find ("VST:" + uid + ":x") == 0);
			std::cerr << "LEGACY_USER_URI " << r.uri << std::endl;
		}
		assert (list[offset].uri != list[offset + 1].uri);
	};

	std::cerr << "LEGACY_USER_BEGIN" << std::endl;
	int const original = Session::vst_current_loading_id;
	int const outer = CCONST ('T', 'e', 's', 't');
	Session::vst_current_loading_id = outer;
	auto const users = descriptor->get_presets (true);
	check_users (users, 0);
	assert (Session::vst_current_loading_id == outer);
	std::cerr << "LEGACY_FACTORY_PRESETS_BEGIN" << std::endl;
	auto const all = descriptor->get_presets (false);
	std::cerr << "LEGACY_FACTORY_PRESETS_END" << std::endl;
	assert (Session::vst_current_loading_id == outer);
	Session::vst_current_loading_id = original;
	check_users (all, allowed ? 3 : 0);
	if (missing) {
		std::filesystem::rename ("/test/held-gain.so", descriptor->path);
	}
	if (!allowed) {
		return;
	}
	string const factory[] = {"0 - Soft voice", "1 - Clear voice", "Preset 2"};
	for (size_t i = 0; i < 3; ++i) {
		auto const& r = all[i];
		assert (r.valid && !r.user && r.label == factory[i]);
		assert (r.uri == "VST:" + uid + ":000" + std::to_string (i));
	}
	// Use a new live instance to recall every returned program and user preset.
	auto plugin = descriptor->load (s);
	assert (plugin && plugin->unique_id () == uid);
	float const factory_values[] = {0.125f, 0.5f, 0.875f};
	for (size_t i = 0; i < 3; ++i) {
		assert (plugin->load_preset (all[i]));
		assert (plugin->get_parameter (0) == factory_values[i]);
	}
	for (size_t i = 0; i < 2; ++i) {
		assert (plugin->load_preset (all[3 + i]));
		assert (plugin->get_parameter (0) == values[i]);
	}
}

static void
create (Session& s, PluginInfoPtr const& descriptor)
{
	auto tracks = s.new_audio_track (2, 2, nullptr, 1, "Dub", PresentationInfo::max_order);
	assert (tracks.size () == 1);
	auto track = tracks.front ();
	auto insert = make_shared<PluginInsert> (s, *track, gain (s, descriptor, 0.25f));
	assert (track->add_processor (insert, PreFader) == 0);

	SourceList sources;
	for (auto ch : {"left", "right"}) {
		auto source = SourceFactory::createWritable (DataType::AUDIO, s, directory + "/" + ch + ".wav", 48000);
		auto file = std::dynamic_pointer_cast<SndFileSource> (source);
		std::vector<Sample> samples (16000, 0.25f);
		assert (file && file->write (samples.data (), samples.size ()) == 16000);
		sources.push_back (source);
	}
	PBD::PropertyList props;
	props.add (Properties::name, string ("VoiceFX"));
	props.add (Properties::start, timepos_t (0));
	props.add (Properties::length, timecnt_t (16000));
	auto region = RegionFactory::create (sources, props);
	track->playlist ()->add_region (region, timepos_t (1000));
	auto fx = make_shared<RegionFxPlugin> (s, region->time_domain (), gain (s, descriptor, 0.5f));
	assert (region->add_plugin (fx));

	auto io = make_shared<IOPlug> (s, gain (s, descriptor, 0.75f), true);
	s.load_io_plugin (io);
}

static void
verify (Session& s, bool blocked)
{
	auto track = std::dynamic_pointer_cast<AudioTrack> (s.route_by_name ("Dub"));
	assert (track);
	auto insert = std::dynamic_pointer_cast<PluginInsert> (track->nth_plugin (0));
	auto regions = track->playlist ()->regions_at (timepos_t (1200));
	assert (regions && regions->size () == 1);
	auto fx = regions->front ()->nth_plugin (0);
	assert (fx && !regions->front ()->nth_plugin (1));
	auto io = s.nth_io_plug (0);
	assert (!s.nth_io_plug (1));
	if (blocked) {
		assert (track->unknown_processors ().size () == 1 && !insert);
		assert (!fx->plugin () && fx->get_count () == 0 && !io);
	} else {
		assert (track->unknown_processors ().empty () && insert && fx->plugin () && io);
		assert (insert->plugin (0)->unique_id () == uid && insert->plugin (0)->get_parameter (0) == 0.25f);
		assert (fx->plugin ()->unique_id () == uid && fx->plugin ()->get_parameter (0) == 0.5f);
		assert (io->plugin ()->unique_id () == uid && io->plugin ()->get_parameter (0) == 0.75f);
	}
}

int
main (int argc, char** argv)
{
	assert (argc == 4 && std::filesystem::current_path () == "/test");
	assert (std::getenv ("HOME") && string (std::getenv ("HOME")) == "/test/home");
	assert (std::getenv ("XDG_CONFIG_HOME") && string (std::getenv ("XDG_CONFIG_HOME")) == "/test/config");
	string const phase = argv[1];
	bool const seed = phase == "seed";
	bool const enumerate = phase.find ("presets-") == 0;
	bool const rescan = phase == "rescan" || phase == "scan-blocked";
	assert (seed || phase == "blocked" || phase == "recover" || enumerate || rescan);
	assert (ARDOUR::init (true, ""));
	Temporal::reset ();
	{
		TestUI ui;
		auto engine = AudioEngine::instance ();
		assert (engine && engine->set_backend ("None (Dummy)", "VST2 guard", ""));
		assert (!engine->set_sample_rate (48000) && !engine->start ());
		Config->set_use_lxvst (true);
		Config->set_use_vst3 (false);
		Config->set_plugin_path_lxvst ("/test/vst");
		auto& manager = PluginManager::instance ();
		manager.refresh (!seed && !rescan); // Recall itself is strictly cache-only.
		auto const& plugins = manager.lxvst_plugin_info ();
		if (phase == "scan-blocked") {
			assert (plugins.empty ());
		} else if (rescan) {
			assert (plugins.size () == 1 && plugins.front ()->unique_id == uid);
		} else {
			assert (plugins.size () == 1);
			auto descriptor = plugins.front ();
			assert (descriptor->unique_id == uid && descriptor->name == "Lab Gain Probe");
			assert (descriptor->path == "/test/vst/gain.so" && descriptor->type == LXVST);
			if (enumerate) {
				Session s (*engine, directory, argv[2]);
				presets (s, descriptor, phase);
			} else {
				BusProfile profile;
				profile.master_out_channels = 2;
				Session s (*engine, directory, argv[2], seed ? &profile : nullptr);
				if (seed) create (s, descriptor);
				verify (s, phase == "blocked");
				assert (s.save_state (argv[3]) == 0);
				if (seed) {
					for (size_t i = 0; i < 2; ++i) {
						auto const record = gain (s, descriptor, values[i])->save_preset (labels[i]);
						assert (record.valid && record.user && record.label == labels[i]);
					}
				}
			}
		}
		engine->stop ();
	}
	ARDOUR::cleanup ();
	std::cout << "LEGACY_OK " << phase << " " << uid << std::endl;
}
