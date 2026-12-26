// SPDX-License-Identifier: GPL-3.0-or-later
// Independent JACK receiver for the private PipeWire test graph.
#include <jack/jack.h>
#include <jack/midiport.h>
#include <atomic>
#include <chrono>
#include <cstdio>
#include <thread>

struct Receiver {
	jack_port_t* clock;
	jack_port_t* audio;
	uint64_t frame = 0;
	uint64_t events[256] {};
	unsigned count = 0;
	bool signal = false;
	std::atomic<bool> complete {false};
};

static int process (jack_nframes_t n, void* arg) {
	auto& r = *static_cast<Receiver*> (arg);
	if (r.complete.load ()) return 0;
	auto a = static_cast<float*> (jack_port_get_buffer (r.audio, n));
	for (unsigned i = 0; i < n; ++i) if (a[i] > .01f || a[i] < -.01f) r.signal = true;
	void* midi = jack_port_get_buffer (r.clock, n);
	auto size = jack_midi_get_event_count (midi);
	for (unsigned i = 0; i < size && r.count < 256; ++i) {
		jack_midi_event_t e;
		if (!jack_midi_event_get (&e, midi, i) && e.size == 1 && e.buffer[0] == 0xf8)
			r.events[r.count++] = r.frame + e.time;
	}
	r.frame += n;
	if (r.count >= 48 && r.signal) r.complete.store (true);
	return 0;
}

int main () {
	jack_status_t status;
	auto client = jack_client_open ("LabCheck", JackNoStartServer, &status);
	if (!client) return 1;
	Receiver r;
	r.clock = jack_port_register (client, "Clock", JACK_DEFAULT_MIDI_TYPE, JackPortIsInput, 0);
	r.audio = jack_port_register (client, "Audio", JACK_DEFAULT_AUDIO_TYPE, JackPortIsInput, 0);
	if (!r.clock || !r.audio || jack_set_process_callback (client, process, &r) || jack_activate (client)) return 2;
	std::puts ("ready");
	std::fflush (stdout);
	for (int i = 0; i < 500 && !r.complete.load (); ++i) std::this_thread::sleep_for (std::chrono::milliseconds (10));
	jack_deactivate (client);
	jack_client_close (client);
	std::printf ("signal=%d count=%u\n", r.signal, r.count);
	for (unsigned i = 0; i < r.count; ++i) std::printf ("%llu\n", (unsigned long long) r.events[i]);
	return !r.complete.load ();
}
