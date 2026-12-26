// SPDX-License-Identifier: GPL-3.0-or-later
#include "lab_plugin_guard.h"
#include <cerrno>
#include <cstdlib>
#include <sys/inotify.h>
#include <unistd.h>
#include <filesystem>
#include <fstream>
#include <iostream>

#ifndef DAWLAB_GUARD_STANDALONE
#include "ardour/ardour.h"
#include "ardour/audioengine.h"
#include "ardour/audio_track.h"
#include "ardour/plugin_manager.h"
#include "ardour/session.h"
#include "ardour/vst3_plugin.h"
#include "test_ui.h"
#endif

// Keep Waf's original NDEBUG for the ABI-sensitive headers above.
#undef NDEBUG
#include <cassert>

namespace fs = std::filesystem;
using Guard = DAWLab::PluginGuard;
using Policy = DAWLab::PluginPolicy;
using Result = Policy::Result;
using Host = Policy::Host;
using Reason = Guard::Reason;
using namespace ARDOUR;

static void
write_bytes (fs::path const& path, std::string const& data)
{
	std::ofstream out (path, std::ios::binary);
	out << data;
	out.close ();
	assert (out);
}

static void
exercise (fs::path const& tmp)
{
	Policy p;
	assert (p.load () == Result::Ok);
	std::string id = "urn:тест:音";
	for (auto type : {LV2, LADSPA, LXVST, VST3}) {
		assert (Guard::check (false, type, id, "").reason == Reason::StandardLoader);
	}
	assert (!fs::exists (p.path ()));
	Policy::Override over;
	over.host = Host::Bridge;
	assert (p.set_override ({"LV2", id}, over) == Result::Ok && p.save () == Result::Ok);
	assert (!Guard::check (false, LV2, id, "").allowed ());
	assert (Guard::check (false, LV2, id + "2", "").allowed ());
	assert (Guard::check (false, LADSPA, id, "").allowed ());
	Policy::Settings defaults;
	defaults.host = Host::Bridge;
	assert (p.set_defaults (defaults) == Result::Ok && p.save () == Result::Ok);
	for (auto type : {LV2, LADSPA, LXVST, VST3}) {
		auto d = Guard::check (false, type, id, "");
		assert (!d.allowed () && d.reason == Reason::NativeBridgeUnavailable && d.status == Result::BridgeUnavailable);
		assert (!Guard::check (false, type, "", "").allowed ());
	}
	for (auto host : {Host::Auto, Host::InProcess}) {
		over.host = host;
		assert (p.set_override ({"LV2", id}, over) == Result::Ok && p.save () == Result::Ok);
		assert (Guard::check (false, LV2, id, "").allowed ());
	}
	assert (p.reset_override ({"LV2", id}) == Result::Ok && p.save () == Result::Ok);
	assert (!Guard::check (false, LV2, id, "").allowed ());
	assert (!Guard::check (false, LV2, id, "", true).allowed ());
	assert (Guard::check (false, LV2, "urn:ardour:a-vapor", "", true).reason == Reason::OutsideScope);
	assert (!Guard::check (false, LV2, "urn:ardour:a-vapor", "").allowed ());
	assert (Guard::check (false, Lua, id, "").reason == Reason::OutsideScope);

	auto ref = tmp / "ref";
	auto fake = tmp / "yabridge";
	fs::create_directory (ref);
	fs::create_directory (fake);
	std::string const elf = "\177ELF" + std::string (20000, 'A');
	write_bytes (ref / "libyabridge-chainloader-vst2.so", elf);
	write_bytes (ref / "libyabridge-vst3.so", elf + "3");
	auto wrapper = fake / "Голос.so";
	fs::copy_file (ref / "libyabridge-chainloader-vst2.so", wrapper);
	assert (Guard::check (false, LXVST, id, wrapper).reason == Reason::Yabridge);
	assert (!Guard::check (false, VST3, id, wrapper).allowed ());
	assert (!Guard::check (false, LV2, id, wrapper).allowed ());
	auto link = fake / "Proxy.so";
	fs::create_symlink (ref / "libyabridge-vst3.so", link);
	assert (Guard::check (false, VST3, id, link).reason == Reason::Yabridge);
	assert (!Guard::check (false, LXVST, id, link).allowed ());
	assert (!Guard::check (false, VST3, id, link.string () + std::string ("\0x", 2)).allowed ());
	auto lookalike = fake / "libyabridge-chainloader-vst2.so";
	write_bytes (lookalike, elf.substr (0, elf.size () - 1) + "B");
	write_bytes (fake / "libyabridge-chainloader-vst2.dll", "fake");
	assert (!Guard::check (false, LXVST, id, lookalike).allowed ());
	assert (!Guard::check (false, LXVST, id, fake).allowed ());
	fs::remove (ref / "libyabridge-vst3.so");
	assert (!Guard::check (false, VST3, id, link).allowed ());

	// Bundle pinning is exclusive, even with a matching XDG reference.
	auto data = tmp / "data" / "yabridge";
	fs::create_directories (data);
	write_bytes (data / "libyabridge-chainloader-vst3.so", elf + "xdg");
	write_bytes (fake / "Other.so", elf + "xdg");
	assert (!Guard::check (false, VST3, id, fake / "Other.so").allowed ());
	assert (::unsetenv ("DAWLAB_YABRIDGE_LIBDIR") == 0);
	assert (Guard::check (false, VST3, id, fake / "Other.so").reason == Reason::Yabridge);
	assert (::setenv ("DAWLAB_YABRIDGE_LIBDIR", ref.c_str (), 1) == 0);

	// A process-thread refusal must not open either file. Confirm that
	// the same watches do fire on the corresponding control-thread call.
	int const fd = ::inotify_init1 (IN_NONBLOCK | IN_CLOEXEC);
	assert (fd >= 0);
	assert (::inotify_add_watch (fd, p.path ().c_str (), IN_OPEN) >= 0);
	assert (::inotify_add_watch (fd, wrapper.c_str (), IN_OPEN) >= 0);
	assert (!Guard::check (true, LXVST, id, wrapper).allowed ());
	char events[1024];
	assert (::read (fd, events, sizeof events) < 0 && errno == EAGAIN);
	assert (Guard::check (false, LXVST, id, wrapper).reason == Reason::Yabridge);
	assert (::read (fd, events, sizeof events) == 2 * sizeof (inotify_event));
	assert (::close (fd) == 0);

	assert (p.reset_all () == Result::Ok && p.save () == Result::Ok);
	assert (Guard::check (false, LXVST, id, lookalike).allowed ());
	write_bytes (p.path (), "invalid");
	assert (Guard::check (false, LXVST, id, wrapper).reason == Reason::PolicyError);
	auto rt = Guard::check (true, LXVST, id, wrapper);
	assert (!rt.allowed () && rt.reason == Reason::ProcessThread && rt.status == Result::NotLoaded);
	std::cout << "PASS  four formats, inheritance, reload, yabridge copies/links, damaged policy, process guard\n";
}

#ifndef DAWLAB_GUARD_STANDALONE
// A test descriptor at the real virtual load boundary. Never touch a plugin DSO.
struct Probe final : VST3PluginInfo {
	int attempts = 0;
	int entries = 0;
	Probe () { name = "Probe"; unique_id = "guard-test-id"; }
	std::vector<Plugin::PresetRecord> get_presets (bool) const override { return {}; }
	PluginPtr load (Session&) override
	{
		++attempts;
		if (!Guard::allow (*this)) return PluginPtr ();
		++entries;
		return PluginPtr ();
	}
};

static void
engine_test (fs::path const& tmp, bool seed)
{
	assert (ARDOUR::init (true, ""));
	Temporal::reset ();
	{
		TestUI ui;
		auto engine = AudioEngine::instance ();
		assert (engine && engine->set_backend ("None (Dummy)", "Guard test", ""));
		assert (!engine->set_sample_rate (48000) && !engine->start ());
		std::string const dir = tmp / "Voice";
		auto probe = std::make_shared<Probe> ();
		if (seed) {
			BusProfile profile;
			profile.master_out_channels = 2;
			Session session (*engine, dir, "Voice", &profile);
			assert (!session.new_audio_track (2, 2, nullptr, 1, "Dub", PresentationInfo::max_order).empty ());
			probe->load (session);
			assert (probe->entries == 1);
			Policy p;
			Policy::Override o;
			o.host = Host::Bridge;
			assert (p.load () == Result::Ok && p.set_override ({"VST3", probe->unique_id}, o) == Result::Ok);
			assert (p.save () == Result::Ok);
			Guard::Lookup outer;
			{
				Guard::Lookup inner;
				assert (!probe->load (session) && probe->attempts == 2 && probe->entries == 1);
				assert (inner.denied () && !outer.denied ());
			}
			assert (!probe->load (session) && outer.denied () && probe->entries == 1);
			assert (!session.save_state (""));
		} else {
			// The mutable manager owns a non-const list but exposes only a const
			// view. Seed it before session creation in this private test process.
			auto& list = const_cast<PluginInfoList&> (PluginManager::instance ().vst3_plugin_info ());
			assert (list.empty ());
			list.push_back (probe);
			{
				Session session (*engine, dir, "Voice");
				auto route = session.route_by_name ("Dub");
				assert (route && route->unknown_processors ().size () == 1);
				assert (probe->attempts == 1 && probe->entries == 0);
				assert (!session.save_state (""));
			}
			list.clear ();
		}
		engine->stop ();
	}
	ARDOUR::cleanup ();
}
#endif

int
main (int argc, char** argv)
{
	assert (argc == 2 && std::getenv ("DAWLAB_GUARD_TEST_DIR") && std::getenv ("XDG_CONFIG_HOME"));
	fs::path const tmp = std::getenv ("DAWLAB_GUARD_TEST_DIR");
	assert (tmp == fs::current_path () && tmp / "config" == std::getenv ("XDG_CONFIG_HOME"));
	std::string const mode = argv[1];
	if (mode == "unit") {
		exercise (tmp);
#ifndef DAWLAB_GUARD_STANDALONE
	} else if (mode == "seed" || mode == "restore") {
		engine_test (tmp, mode == "seed");
#endif
	} else {
		return 2;
	}
}
