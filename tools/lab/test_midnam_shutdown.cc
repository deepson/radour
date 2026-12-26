// SPDX-License-Identifier: GPL-3.0-or-later
// Exercise both active and absent MIDNAM workers in a private CLI process.
#include <atomic>
#include <chrono>
#include <cstdlib>
#include <iostream>
#include <memory>
#include <string>
#include <thread>

#include "common.h"
#include "ardour/midi_patch_manager.h"

using MIDI::Name::MidiPatchManager;

static void
check (bool condition, const char* message)
{
	if (!condition) {
		std::cerr << message << std::endl;
		std::_Exit (1);
	}
}

int
main ()
{
	const bool disabled = std::getenv ("ARDOUR_NO_PATCHFILES") != nullptr;
	std::atomic<int> starts {0};
	std::atomic<bool> release {false};
	std::atomic<bool> resumed {false};
	PBD::ScopedConnection gate;
	// Hold the loader at its first notification. A fast machine must still
	// exercise the shutdown branch while the worker is known to be alive.
	PBD::ThreadCreatedWithRequestSize.connect_same_thread (gate, [&] (pthread_t, std::string name, uint32_t) {
		if (name == "midi-patch-manager") {
			++starts;
			while (!release) {
				std::this_thread::sleep_for (std::chrono::milliseconds (1));
			}
			resumed = true;
		}
	});
	SessionUtils::init ();
	check (ARDOUR::init (true, ""), "Second init while active failed");
	auto& manager = MidiPatchManager::instance ();
	manager.load_midnams_in_thread ();
	if (!disabled) {
		while (starts == 0) {
			std::this_thread::sleep_for (std::chrono::milliseconds (1));
		}
	}

	// The lifetime of this slot tells us whether cleanup really destroyed the
	// manager, even if a stale worker happens to exit just before cancellation.
	PBD::ScopedConnection watch;
	auto token = std::make_shared<int> (1);
	std::weak_ptr<int> observed = token;
	manager.PatchesChanged.connect_same_thread (watch, [token] {});
	token.reset ();

	std::thread unblock ([&] {
		std::this_thread::sleep_for (std::chrono::milliseconds (100));
		release = true;
	});
	if (std::getenv ("TEST_RECREATE_MIDNAM")) {
		MidiPatchManager::destroy ();
		MidiPatchManager::destroy ();
		check (observed.expired (), "Listener retained after destroy");
		MidiPatchManager::instance ().load_midnams_in_thread ();
	}
	SessionUtils::cleanup ();
	unblock.join ();
	check (observed.expired (), "MIDNAM manager outlived cleanup");
	check (resumed == !disabled, "Loader cancelled or unexpected worker");
	const int expected = disabled ? 0 : (std::getenv ("TEST_RECREATE_MIDNAM") ? 2 : 1);
	check (starts == expected, "Unexpected number of loader threads");
	return 0;
}
