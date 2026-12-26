// SPDX-License-Identifier: GPL-3.0-or-later
// Exercise the real async check without opening a display or calling start().
#include "lab_installer.cc"

#include <atomic>
#include <cassert>
#include <fstream>
#include <iostream>

void DAWLab::show_installed_windows (Gtk::Window&, InstalledWindowsProfile const&) { std::abort (); }

#ifdef NDEBUG
#error Installer acceptance requires active assertions
#endif

namespace fs = std::filesystem;
using namespace DAWLab;

template<class Predicate>
void
until (Predicate done)
{
	const auto end = g_get_monotonic_time () + 5000000;
	while (!done ()) {
		assert (g_get_monotonic_time () < end);
		g_main_context_iteration (nullptr, false);
		g_usleep (1000);
	}
}

int
main (int argc, char** argv)
{
	assert (argc == 3 && !g_getenv ("DISPLAY") && !g_getenv ("WAYLAND_DISPLAY"));
	const fs::path root = argv[1];
	assert (root.is_absolute () && fs::current_path () == root && root / "Home" == g_getenv ("HOME"));
	const auto dir = root / "Studio Test/lib/ardour9";
	const std::string mode = argv[2];
	Paths choices;
	if (mode == "proton") {
		choices.exe = (root / "Установка '$HOME' & (1).EXE").string ();
		choices.wine = (root / "Proton Test/proton").string ();
		choices.prefix = (root / "compatdata/1/pfx").string ();
	}
	choices.dxvk = mode == "flags";
	choices.vkd3d = mode == "flags";
	assert (arguments (choices, dir.string (), false).empty ());
	const auto args = compat_arguments (choices, dir.string ());
	assert (!args.empty () && args.front () == dir / "dawlab-compat-check");
	auto* cancel = g_cancellable_new ();
	std::atomic<bool> disposed {false};
	g_object_weak_ref (G_OBJECT (cancel), [] (gpointer arg, GObject*) {
		*static_cast<std::atomic<bool>*> (arg) = true;
	}, &disposed);
	unsigned calls = 0;
	auto callback = std::make_shared<Completion> ([&] (const Compatibility& result) {
		assert (g_main_context_is_owner (g_main_context_default ()));
		++calls;
		std::cout << nlohmann::json {{"title", result.title}, {"text", result.text}}.dump () << '\n';
	});
	begin_check (args, cancel, callback);
	assert (!calls);
	const bool closed = mode == "close";
	pid_t child = 0;
	if (closed) {
		until ([&] { return fs::exists (dir / "pid"); });
		std::ifstream (dir / "pid") >> child;
		assert (child > 1);
		callback.reset ();
		g_cancellable_cancel (cancel);
	} else {
		until ([&] { return calls; });
	}
	g_object_unref (cancel);
	until ([&] { return disposed.load (); });
	assert (calls == (closed ? 0u : 1u));
	if (closed) {
		until ([&] { return !fs::exists (fs::path ("/proc") / std::to_string (child)); });
	}
	return 0;
}
