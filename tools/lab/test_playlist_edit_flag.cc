// SPDX-License-Identifier: GPL-3.0-or-later
// Standalone C++17 check of the actual flag. No engine, audio device or GUI.
#include <array>
#include <atomic>
#undef NDEBUG
#include <cassert>
#include <iostream>
#include <thread>
#include "ardour/playlist_edit.h"

using ARDOUR::PlaylistEditFlag;

int
main ()
{
	PlaylistEditFlag first, second;
	for (unsigned i = 0; i < 10000; ++i) {
		first.publish ();
	}
	assert (!second.take ());
	assert (first.take ());
	assert (!first.take ());
	second.publish ();
	assert (!first.take ());
	assert (second.take ());

	PlaylistEditFlag session;
	std::array<PlaylistEditFlag, 2> reader;
	/* A reader already visited publishes again before the scan ends.
	 * A second reader publishes just before it would be visited. */
	reader[0].publish ();
	session.publish ();
	assert (session.take () && reader[0].take ());
	reader[0].publish ();
	session.publish ();
	reader[1].publish ();
	session.publish ();
	assert (reader[1].take ());
	assert (session.take () && reader[0].take () && !reader[1].take ());
	assert (!session.take ());

	/* Both writers race the scan and stop on their last edit. No final
	 * notification or unconditional sweep may rescue a missed request. */
	constexpr unsigned count = 50000;
	std::atomic<unsigned> value[2] {{0}, {0}};
	std::array<unsigned, 2> observed {};
	std::atomic<unsigned> done {0};
	auto writer = [&] (unsigned i) {
		for (unsigned n = 1; n <= count; ++n) {
			value[i].store (n, std::memory_order_relaxed);
			reader[i].publish ();
			session.publish ();
		}
		++done;
	};
	std::thread a (writer, 0), b (writer, 1);
	auto scan = [&] {
		if (!session.take ()) {
			return;
		}
		for (unsigned i = 0; i < reader.size (); ++i) {
			if (reader[i].take ()) {
				observed[i] = value[i].load (std::memory_order_relaxed);
			}
		}
	};
	while (done.load () != 2) {
		scan ();
	}
	a.join ();
	b.join ();
	scan ();
	assert (!session.pending ());
	for (unsigned i = 0; i < reader.size (); ++i) {
		assert (observed[i] == count && !reader[i].pending ());
	}
	std::cout << "PASS playlist flags (two sessions, two publishers)" << std::endl;
}
