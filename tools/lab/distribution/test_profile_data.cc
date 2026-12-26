// SPDX-License-Identifier: GPL-3.0-or-later
// Built and called only by test_profile_data.py inside an isolated Dummy environment.
#include <clocale>
#include <cstdlib>
#include <filesystem>
#include <iostream>
#include <libintl.h>
#include <nlohmann/json.hpp>

#include <glibmm/miscutils.h>
#include "ardour/ardour.h"
#include "ardour/audio_backend.h"
#include "ardour/audioengine.h"
#include "ardour/audio_port.h"
#include "ardour/clip_library.h"
#include "ardour/demo_sessions.h"
#include "ardour/filesystem_paths.h"
#include "ardour/lab_locale.h"
#include "ardour/rc_configuration.h"
#include "ardour/recent_sessions.h"
#include "ardour/revision.h"
#include "ardour/route.h"
#include "ardour/search_paths.h"
#include "ardour/session.h"
#include "ardour/vst2_scan.h"
#include "ardour/vst3_scan.h"
#include "pbd/file_utils.h"
#include "test_ui.h"

// Match the configured ABI while compiling Ardour headers.
#undef NDEBUG
#include <cassert>

using namespace ARDOUR;
namespace fs = std::filesystem;
using Json = nlohmann::json;

static std::string
find (const PBD::Searchpath& paths, const std::string& file)
{
	std::string path;
	assert (PBD::find_file (paths, file, path));
	return path;
}

int
main (int argc, char** argv)
{
	assert (argc == 2 && fs::is_directory ("/isolated-profile-test"));
	const fs::path home = std::getenv ("HOME");
	assert (home.parent_path () == fs::current_path ());
	const std::string locale_dir = DAWLab::init_cli_locale ("/missing/locale");
	assert (ARDOUR::init (false, locale_dir.c_str ()));
	Temporal::reset ();
	Json out;
	{
		TestUI ui;
		auto* engine = AudioEngine::instance ();
		assert (engine && engine->set_backend ("None (Dummy)", "Profile test", ""));
		assert (!engine->set_sample_rate (48000) && !engine->start ());
		out["backend"] = engine->current_backend_name ();
		out["locale"] = locale_dir;
		out["audio"] = dgettext ("ardour9", "Audio");
		out["numeric"] = std::setlocale (LC_NUMERIC, nullptr);
		out["translated"] = translations_are_enabled ();
		out["config"] = user_config_directory ();
		out["cache"] = user_cache_directory ();
		out["index2"] = vst2_cache_file ("/native/Voice.so");
		out["index3"] = vst3_cache_file ("/native/Voice.vst3");
		out["data"] = Glib::get_user_data_dir ();
		out["xbel"] = fs::exists (fs::path (Glib::get_user_data_dir ()) / "recently-used.xbel");
		out["bookmarks"] = fs::exists (home / ".gtk-bookmarks");
		for (auto key : {"PATH", "WINEPREFIX", "DAWLAB_WINDOWS_VST2", "DAWLAB_WINDOWS_VST3",
		                 "LXVST_PATH", "VST3_PATH", "XDG_DATA_HOME"}) {
			if (const auto* value = std::getenv (key)) {
				out["env"][key] = value;
			}
		}
		out["midi"] = user_midi_map_directory ();
		out["user_map"] = find (system_midi_map_search_path (), "Voice.map");
		out["factory_map"] = find (system_midi_map_search_path (), "AKAI_APCmini.map");
		std::string version (revision);
		const auto dash = version.find ('-');
		out["keyfile"] = "dawlab" + (dash == version.npos ? "" : "-" + version.substr (0, dash)) + ".keys";
		out["bindings"] = find (ardour_config_search_path (), out["keyfile"].get<std::string> ());
		out["factory_keys"] = find (ardour_config_search_path (), "ardour.keys");
		out["native_vst2"] = Config->get_plugin_path_lxvst ();
		out["native_vst3"] = Config->get_plugin_path_vst3 ();
		out["default_clips"] = platform_default_clip_library_dir ();
		out["demos"] = demo_session_dir ();
		out["saved_clips"] = Config->get_clip_library_dir ();
		out["recent_root"] = Config->get_default_session_parent_dir ();
		out["manual"] = Config->get_input_auto_connect () == ManualConnect;
		const std::string mode (argv[1]);
		const bool create = mode != "read";
		if (create) {
			Config->set_default_session_parent_dir ((home / "Мои проекты").string ());
			Config->set_input_auto_connect (ManualConnect);
			if (mode == "custom") {
				Config->set_plugin_path_lxvst ((home / "Мои VST2").string ());
				Config->set_plugin_path_vst3 ((home / "Мои VST3").string ());
				Config->set_clip_library_dir ((home / "Samples").string ());
			}
		}
		out["clips"] = clip_library_dir (true);
		const auto dir = (home / "Мои проекты/Voice").string ();
		{
			BusProfile profile;
			profile.master_out_channels = 2;
			Session session (*engine, dir, "Voice", create ? &profile : nullptr);
			assert (session.wait_for_auto_connect ());
			auto master = session.master_out ();
			assert (master);
			if (create) {
				// Cross the channels so defaults cannot mask lost session wiring.
				auto output = master->output ();
				assert (!output->disconnect ());
				assert (!output->connect (output->audio (0), "system:playback_2"));
				assert (!output->connect (output->audio (1), "system:playback_1"));
				assert (!session.save_state_after_auto_connect (""));
				assert (!store_recent_sessions ("Voice", dir));
			}
			for (unsigned i = 0; i < 2; ++i) {
				std::vector<std::string> ports;
				master->output ()->audio (i)->get_connections (ports);
				out["ports"].push_back (ports);
			}
		}
		RecentSessions recent;
		assert (!read_recent_sessions (recent) && !recent.empty ());
		out["recent"] = recent.front ().second;
		assert (!Config->save_state ());
		engine->stop ();
	}
	ARDOUR::cleanup ();
	std::cout << "REPORT " << out.dump () << std::endl;
}
