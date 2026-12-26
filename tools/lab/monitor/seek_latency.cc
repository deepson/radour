// SPDX-License-Identifier: GPL-3.0-or-later
// One persistent decoder per file, the same render path as the GTK worker.
#define DAWLAB_MONITOR_DECODER_ONLY
#include "lab_monitor.cc"

#include <chrono>
#include <iostream>

namespace {

// Read the actual converted picture, including the previous picture if render()
// skipped a redraw. The stripe is white, black, 12 bits LSB first, black, white.
int frame_id (const Picture& picture)
{
	if (picture.width != 640 || picture.height != 360) {
		throw Error ("Unexpected output dimensions");
	}
	int id = 0;
	for (int cell = 0; cell < 16; ++cell) {
		const int x = (2 * cell + 1) * picture.width / 32;
		const int y = picture.height / 16;
		const int green = (picture.pixels.at (y * picture.pitch + x) >> 8) & 255;
		if (green > 64 && green < 192) return -1;
		const bool white = green >= 192;
		if (cell >= 2 && cell < 14) {
			if (white) id |= 1 << (cell - 2);
		} else if (white != (cell == 0 || cell == 15)) {
			return -1;
		}
	}
	return id;
}

} // namespace

int main (int argc, char** argv)
{
	if (argc != 2) return 2;
	using Clock = std::chrono::steady_clock;
	std::atomic<bool> stop {false};
	std::atomic<uint64_t> revision {1};
	Playback playback;
	Request request;
	request.video = argv[1];
	request.width = 640;
	request.height = 360;
	request.revision = 1;
	std::shared_ptr<Picture> shown;
	try {
		while (std::cin >> request.position) {
			const auto start = Clock::now ();
			auto result = playback.render (request, stop, revision);
			const auto elapsed = Clock::now () - start;
			if (!result.message.empty ()) throw Error (result.message);
			const bool redraw = bool (result.picture);
			if (redraw) shown = std::move (result.picture);
			if (result.revision != request.revision || !shown || !playback.movie) {
				throw Error ("Missing or cancelled frame");
			}
			std::cout << request.position << ' ' << playback.movie->current->pts << ' '
			          << frame_id (*shown) << ' ' << int (redraw) << ' '
			          << std::chrono::duration_cast<std::chrono::nanoseconds> (elapsed).count () << '\n';
		}
		if (!std::cin.eof ()) return 2;
	} catch (const std::exception& e) {
		std::cerr << request.video << " at " << request.position << " us: " << e.what () << '\n';
		return 1;
	}
	return 0;
}
