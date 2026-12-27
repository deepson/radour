// SPDX-License-Identifier: GPL-3.0-or-later
// Private JACK source for capture_ui.py. Each sample encodes its index in
// an exactly representable positive float. A missing or repeated block is
// distinguishable from silence, even at the last partial period of a take.
#include <jack/jack.h>
#include <atomic>
#include <cstdio>
#include <unistd.h>

struct Ramp {
	jack_port_t* port;
	unsigned cursor = 0;
};

static int process (jack_nframes_t n, void* opaque)
{
	auto& ramp = *static_cast<Ramp*> (opaque);
	auto* out = static_cast<float*> (jack_port_get_buffer (ramp.port, n));
	for (jack_nframes_t i = 0; i < n; ++i) {
		out[i] = (ramp.cursor + 1) / 262144.f;
		if (++ramp.cursor == 65521) ramp.cursor = 0;
	}
	return 0;
}

// Separate client, tapped at the same virtual microphone as Radour. Keep
// diagnostics off the JACK callback. A loss here independently of the WAV
// identifies a source/graph discontinuity, never a successful capture.
struct Tap {
	jack_port_t* port;
	float expected = 0;
	// Publish only complete, immutable records. A bad block must not stall
	// the tap or overwrite the first evidence while the reader is busy.
	struct Miss {
		unsigned block;
		jack_nframes_t index;
		float expected;
		float actual;
	};
	static constexpr unsigned capacity = 64;
	Miss misses[capacity] {};
	std::atomic<unsigned> blocks {0}, gaps {0}, xruns {0};
};
static_assert (std::atomic<unsigned>::is_always_lock_free);

static int observe (jack_nframes_t n, void* opaque)
{
	auto& tap = *static_cast<Tap*> (opaque);
	auto* in = static_cast<float*> (jack_port_get_buffer (tap.port, n));
	for (jack_nframes_t i = 0; i < n; ++i) {
		const float sample = in[i] * 262144.f;
		if (tap.expected && tap.expected != sample) {
			const auto gap = tap.gaps.load (std::memory_order_relaxed);
			if (gap < Tap::capacity) {
				tap.misses[gap] = {tap.blocks.load (std::memory_order_relaxed), i, tap.expected, sample};
			}
			tap.gaps.store (gap + 1, std::memory_order_release);
		}
		tap.expected = sample == 0 ? 0 : (sample == 65521 ? 1 : sample + 1);
	}
	if (tap.expected) tap.blocks.fetch_add (1, std::memory_order_relaxed);
	return 0;
}

static int xrun (void* opaque)
{
	static_cast<Tap*> (opaque)->xruns.fetch_add (1, std::memory_order_relaxed);
	return 0;
}

static int monitor ()
{
	auto* client = jack_client_open ("RadourTap", JackNoStartServer, nullptr);
	if (!client) return 2;
	Tap tap {jack_port_register (client, "tap", JACK_DEFAULT_AUDIO_TYPE, JackPortIsInput, 0)};
	if (!tap.port || jack_set_process_callback (client, observe, &tap)
	    || jack_set_xrun_callback (client, xrun, &tap) || jack_activate (client)) return 3;
	puts (jack_port_name (tap.port));
	fflush (stdout);
	unsigned reported = 0;
	while (getchar () != EOF) {
		const auto gaps = tap.gaps.load (std::memory_order_acquire);
		while (reported < gaps && reported < Tap::capacity) {
			auto const& miss = tap.misses[reported++];
			fprintf (stderr, "JACK input gap block %u index %u expected %.9g actual %.9g\n",
			         miss.block, miss.index, miss.expected, miss.actual);
		}
		printf ("%u %u %u\n", tap.blocks.load (), gaps, tap.xruns.load ());
		fflush (stdout);
	}
	jack_client_close (client);
	return 0;
}

int main (int argc, char**)
{
	if (access ("/test/capture.json", R_OK) || !access ("/dev/snd", F_OK)) return 1;
	if (argc > 1) return monitor ();
	auto* client = jack_client_open ("RadourRamp", JackNoStartServer, nullptr);
	if (!client) return 2;
	Ramp ramp {jack_port_register (client, "ramp", JACK_DEFAULT_AUDIO_TYPE, JackPortIsOutput, 0)};
	if (!ramp.port || jack_set_process_callback (client, process, &ramp) || jack_activate (client)) return 3;
	puts (jack_port_name (ramp.port));
	fflush (stdout);
	for (;;) pause ();
}
