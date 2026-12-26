// SPDX-License-Identifier: GPL-3.0-or-later
// Exercise the exact private editor code. Never call Gtk::Main or open a window.
#include "lab_plugin_dialog.cc"

// This model-only test never opens subdialogs or inspects a live engine.
void DAWLab::show_scan_windows (Gtk::Window&, const std::string&, const std::string&) { std::abort (); }
void DAWLab::show_pair_windows (Gtk::Window&) { std::abort (); }
void DAWLab::show_current_rt_inspector (Gtk::Window&) { std::abort (); }
void DAWLab::show_installer (Gtk::Window&, const std::string&, const std::string&) { std::abort (); }

#include <cassert>
#include <cstdlib>
#include <filesystem>
#include <fstream>
#include <type_traits>

#ifdef NDEBUG
#error Dialog acceptance requires active assertions
#endif

namespace fs = std::filesystem;
using namespace DAWLab;

int
main (int argc, char** argv)
{
	using Entry = void (*) (Gtk::Window&, const std::string&, const std::string&, const std::string&);
	static_assert (std::is_same_v<decltype (&show_plugin_dialog), Entry>);
	assert (argc == 2 && std::getenv ("XDG_CONFIG_HOME"));
	const fs::path root (argv[1]);
	assert (root.is_absolute () && fs::current_path () == root);
	assert (root / "config" == std::getenv ("XDG_CONFIG_HOME"));
	assert (!fs::exists (root / "config"));

	GdkEventKey event {};
	event.keyval = GDK_Return;
	assert (!save_shortcut (event));
	event.state = GDK_CONTROL_MASK | GDK_LOCK_MASK;
	assert (save_shortcut (event));
	event.keyval = GDK_KP_Enter;
	assert (save_shortcut (event));
	event.state |= GDK_MOD1_MASK;
	assert (!save_shortcut (event));
	event.keyval = GDK_Escape;
	event.state = GDK_CONTROL_MASK;
	assert (!save_shortcut (event));

	Editor defaults ({ "", "" });
	assert (defaults.global () && defaults.load () == Result::Ok);
	const fs::path file (defaults.policy.path ());
	assert (file.parent_path () == root / "config" / "dawlab9");
	for (const Policy::Key& key : { Policy::Key { "VST3", "" }, { "", "123" }, { "bad", "123" }, { "LV2", "\n" } }) {
		Editor invalid (key);
		assert (!invalid.global () && invalid.load () == Result::InvalidKey);
	}

	auto draft = defaults.read ();
	assert (draft.values.host == Host::Auto && draft.values.wine.empty ());
	draft.values.wine = "relative";
	assert (defaults.save (draft) == Result::InvalidWine);
	draft.values.wine.clear ();
	draft.values.prefix = "/a/../b";
	assert (defaults.save (draft) == Result::InvalidPrefix);
	assert (!fs::exists (file));

	const auto wine = root / "Wine тест";
	const auto prefix = root / "Префикс";
	std::ofstream (wine) << "synthetic fixture\n";
	fs::create_directory (prefix);
	draft.values = { Host::InProcess, wine.string (), prefix.string (), true, true };
	assert (!defaults.path_warning (draft).empty ());
	fs::permissions (wine, fs::perms::owner_all);
	assert (defaults.path_warning (draft).empty ());
	draft.values.prefix = wine.string ();
	assert (!defaults.path_warning (draft).empty ());
	draft.values.prefix = prefix.string ();
	assert (!fs::exists (file));
	assert (defaults.save (draft) == Result::Ok);

	Editor native ({ "LV2", "urn:тест:1" });
	assert (!native.global () && !native.windows () && native.load () == Result::Ok);
	auto local = native.read ();
	for (bool inherit : local.inherit) assert (inherit);
	assert (local.values.wine == wine && local.values.prefix == prefix);
	assert (local.values.host == Host::InProcess && local.values.dxvk && local.values.vkd3d);
	const auto original = native.policy.revision ();
	local.inherit.fill (false);
	local.values = { Host::Bridge, "", "", false, false };
	assert (native.save (local) == Result::Ok);
	assert (native.load () == Result::Ok && native.policy.revision () != original);
	auto saved = native.read ();
	for (bool inherit : saved.inherit) assert (!inherit);
	assert (saved.values.wine.empty () && saved.values.prefix.empty ());
	assert (!saved.values.dxvk && !saved.values.vkd3d);
	assert (native.policy.resolve (native.key, {}).status == Result::BridgeUnavailable);

	// Discarding a reset draft is Cancel. No write and no mutation of the loaded snapshot.
	const auto revision = native.policy.revision ();
	auto reset = native.read (true);
	for (bool inherit : reset.inherit) assert (inherit);
	assert (reset.values.wine == wine && native.read ().values.wine.empty ());
	assert (native.load () == Result::Ok && native.policy.revision () == revision);
	assert (native.read ().values.host == Host::Bridge);

	// Concurrent edit. Reload explicitly, as the dialog must before another save.
	assert (defaults.save (defaults.read (true)) == Result::Conflict);
	assert (defaults.load () == Result::Ok);
	assert (defaults.save (defaults.read (true)) == Result::Ok);
	assert (native.load () == Result::Ok && native.policy.defaults ().wine.empty ());
	assert (native.read ().values.host == Host::Bridge);
	assert (native.save (native.read (true)) == Result::Ok);
	assert (native.load () == Result::Ok && native.policy.overrides ().empty ());

	// Explicit Auto is distinct from inheriting even when the displayed value matches.
	auto custom = native.read ();
	custom.inherit[Native] = false;
	assert (native.save (custom) == Result::Ok && native.load () == Result::Ok);
	assert (!native.read ().inherit[Native] && native.read ().values.host == Host::Auto);
	assert (defaults.load () == Result::Ok);
	auto bridge = defaults.read ();
	bridge.values.host = Host::Bridge;
	assert (defaults.save (bridge) == Result::Ok && native.load () == Result::Ok);
	assert (native.policy.resolve (native.key, {}).host == Host::InProcess);
	assert (native.save (native.read (true)) == Result::Ok);
	assert (defaults.load () == Result::Ok);
	assert (defaults.save (defaults.read (true)) == Result::Ok);

	for (auto format : { "Windows_VST", "Windows_VST3" }) {
		Editor windows ({ format, "123" });
		assert (windows.windows () && windows.load () == Result::Ok);
		auto patch = windows.read ();
		patch.inherit[Prefix] = patch.inherit[DXVK] = false;
		patch.values.prefix = prefix.string ();
		patch.values.dxvk = true;
		assert (windows.save (patch) == Result::Ok && windows.load () == Result::Ok);
		auto over = windows.policy.get_override (windows.key);
		assert (!over.host && !over.wine && !over.vkd3d && over.dxvk == true && over.prefix == prefix.string ());
		auto decision = windows.policy.resolve (windows.key, {});
		assert (decision.host == Host::Bridge && decision.status == Result::BridgeUnavailable);
	}
	Editor vst3 ({ "VST3", "123" });
	assert (!vst3.windows () && vst3.load () == Result::Ok);
	assert (vst3.policy.overrides ().size () == 2 && !vst3.read ().values.dxvk);
	assert (vst3.policy.resolve (vst3.key, {}).host == Host::InProcess);
	Policy::Runtime runtime;
	runtime.windows = true;
	assert (vst3.policy.resolve (vst3.key, runtime).status == Result::BridgeUnavailable);

	std::ofstream (file) << "damaged\n";
	assert (defaults.load () == Result::InvalidFile);
	assert (defaults.save (draft) != Result::Ok);
	assert (fs::file_size (file) == 8);
}
