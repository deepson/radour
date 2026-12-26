// SPDX-License-Identifier: GPL-3.0-or-later
// Private headless driver for the integrated, unmodified Linux libardour.
#include <array>
#include <cstdlib>
#include <filesystem>
#include <iostream>
#include <sys/inotify.h>

#include "ardour/ardour.h"
#include "ardour/audio_track.h"
#include "ardour/audioengine.h"
#include "ardour/linux_vst_support.h"
#include "ardour/plugin_insert.h"
#include "ardour/plugin_manager.h"
#include "ardour/rc_configuration.h"
#include "ardour/session.h"
#include "ardour/unknown_processor.h"
#include "ardour/vst3_plugin.h"
#include "test_ui.h"
#include "test_guard_vst3_trace.h"

// Preserve Waf's ABI in headers. These UI symbols are required by the
// LXVST-enabled build even though LXVST is disabled in this test.
#undef NDEBUG
#include <cassert>
int vstfx_init (void*) { return 0; }
void vstfx_destroy_editor (VSTState*) {}
void vstfx_exit () {}

using namespace ARDOUR;
using std::string;
using Descriptors = std::array<PluginInfoPtr, 2>;
static char const* const ids[] = {"4441574C414247554152445653543331", "urn:dawlab:guard-lv2"};
static unsigned const ports[] = {0, 4};
static float const values[] = {0.625f, 0.25f};

static void
create (Session& s, Descriptors const& info)
{
	auto tracks = s.new_audio_track (2, 2, nullptr, 1, "Dub", PresentationInfo::max_order);
	assert (tracks.size () == 1);
	auto track = tracks.front ();
	for (unsigned i = 0; i < info.size (); ++i) {
		auto p = info[i]->load (s);
		assert (p && p->unique_id () == ids[i]);
		auto insert = std::make_shared<PluginInsert> (s, *track, p);
		assert (!track->add_processor (insert, PreFader));
		auto control = insert->automation_control (Evoral::Parameter (PluginAutomation, 0, ports[i]));
		assert (control);
		control->set_value (values[i], PBD::Controllable::NoGroup);
		if (!i) std::dynamic_pointer_cast<VST3Plugin> (p)->update_contoller_param ();
		assert (p->get_parameter (ports[i]) == values[i]);
	}
}

static void
verify (Session& s, unsigned blocked, string const& phase)
{
	auto track = s.route_by_name ("Dub");
	assert (track);
	unsigned index = 0;
	for (unsigned n = 0;; ++n) {
		auto proc = track->nth_processor (n);
		if (!proc) break;
		auto missing = std::dynamic_pointer_cast<UnknownProcessor> (proc);
		auto insert = std::dynamic_pointer_cast<PluginInsert> (proc);
		if (!missing && !insert) continue;
		unsigned const i = index++;
		assert (i < 2);
		if (blocked & (1u << i)) {
			assert (missing && !insert);
			continue;
		}
		assert (insert);
		auto p = insert->plugin (0);
		assert (p && p->unique_id () == ids[i]);
		assert (p->get_parameter (ports[i]) == values[i]);
		assert (insert->enabled () == (phase != "enable"));
		// Matches the query made for the processor tooltip. No actual view.
		bool const has_editor = p->has_editor ();
		assert (has_editor == (i == 1));
		if (phase == "disable") insert->deactivate ();
		if (phase == "enable") insert->activate ();
		assert (insert->enabled () == (phase != "disable"));
	}
	assert (index == 2);
}

static void
catalog (Descriptors const& info)
{
	auto v3 = info[0]->get_presets (true); // VST3PluginInfo requires user_only
	assert (v3.size () == 1 && v3.front ().label == "Voice" && v3.front ().user);
	auto lv2 = info[1]->get_presets (false);
	assert (lv2.size () == 1 && lv2.front ().label == "Quiet" && !lv2.front ().user);
	assert (info[1]->get_presets (true).empty ());
}

int
main (int argc, char** argv)
{
	assert (argc == 5 && std::filesystem::current_path () == "/test");
	assert (std::getenv ("HOME") && string (std::getenv ("HOME")) == "/test/home");
	assert (std::getenv ("XDG_CONFIG_HOME") && string (std::getenv ("XDG_CONFIG_HOME")) == "/test/config");
	string const phase = argv[1];
	unsigned const blocked = std::stoul (argv[4]);
	bool const scanning = phase == "external" || phase == "internal";
	int watch = -1;
	if (phase == "manifest") {
		watch = inotify_init1 (IN_NONBLOCK | IN_CLOEXEC);
		assert (watch >= 0);
		assert (inotify_add_watch (watch, "/test/dynamic/Manifest.lv2/manifest.ttl", IN_OPEN) >= 0);
	}
	trace_guard ("driver.start");
	assert (ARDOUR::init (true, ""));
	Temporal::reset ();
	{
		TestUI ui;
		auto engine = AudioEngine::instance ();
		assert (engine && engine->set_backend ("None (Dummy)", "VST3 LV2 guard", ""));
		assert (!engine->set_sample_rate (48000) && !engine->start ());
		Config->set_use_lxvst (false);
		Config->set_use_vst3 (true);
		Config->set_plugin_path_vst3 ("/test/vst3");
		auto& manager = PluginManager::instance ();
		if (scanning) assert (PluginManager::vst3_scanner_bin_path.empty () == (phase == "internal"));
		manager.refresh (!scanning);
		trace_guard ("driver.catalog");
		auto const& v3 = manager.vst3_plugin_info ();
		auto const& lv2 = manager.lv2_plugin_info ();
		assert (lv2.size () == 1);
		// If cold discovery is refused without a scanner, no VST3
		// descriptor will be available. That is a safe outcome too.
		assert (v3.size () == 1 || (phase == "internal" && v3.empty ()));
		Descriptors info {v3.empty () ? nullptr : v3.front (), lv2.front ()};
		for (unsigned i = 0; i < info.size (); ++i) {
			if (!info[i]) continue;
			std::cout << "descriptor " << info[i]->name << " " << info[i]->unique_id << std::endl;
			assert (info[i]->unique_id == ids[i]);
		}
		bool const presets = phase == "catalog" || phase == "manifest";
		if (presets) catalog (info);
		if (watch >= 0) {
			char events[1024];
			assert (read (watch, events, sizeof events) > 0);
			close (watch);
		}
		if (!scanning) {
			bool const seed = phase == "seed";
			BusProfile profile;
			profile.master_out_channels = 2;
			Session s (*engine, "/test/Voice", argv[2], seed ? &profile : nullptr);
			if (presets) {
				for (auto const& d : info) assert (!d->load (s));
			} else {
				if (seed) create (s, info);
				verify (s, blocked, phase);
				assert (!s.save_state (argv[3]));
			}
		}
		engine->stop ();
	}
	ARDOUR::cleanup ();
	std::cout << "GUARD_OK " << phase << std::endl;
}
