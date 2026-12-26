// SPDX-License-Identifier: GPL-3.0-or-later
#include "ring.h"
#include <algorithm>
#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <new>
#include <signal.h>
#include <sys/mman.h>
#include <sys/prctl.h>
#include <sys/wait.h>
#include <unistd.h>
#include <vector>

namespace {
using namespace LabIPC;
using Clock = std::chrono::steady_clock;

#define CHECK(x) do { if (!(x)) { std::fprintf (stderr, "FAIL line %d: %s\n", __LINE__, #x); std::exit (1); } } while (0)

enum Mode : uint64_t { Echo, Gain, Invert, Reject, BadShape, BadEvents };
struct Fixture {
	Shared mem {UINT64_MAX - 5}; // exercise rollover in the first queue
	alignas (alignment) std::atomic<uint64_t> mode {Echo}, stall {0}, quit {0};
	alignas (alignment) std::atomic<uint64_t> pid {0}, timing {0}, entered {0}, calls {0}, epoch {0};
};

// Only the test supervisor polls. No clock or wait in the ring API.
inline void
relax ()
{
#if defined(__x86_64__) || defined(__i386__)
	__builtin_ia32_pause ();
#elif defined(__aarch64__)
	asm volatile ("yield");
#endif
}

template<class Predicate>
void
await (Predicate ready)
{
	auto limit = Clock::now () + std::chrono::seconds (3);
	for (unsigned n = 0; !ready (); ++n) {
		relax ();
		if ((n & 4095) == 4095) {
			CHECK (Clock::now () < limit);
		}
	}
}

uint32_t
bits (float const& f)
{
	uint32_t u;
	std::memcpy (&u, &f, sizeof u);
	return u;
}

// The timing path touches every active sample. Flip polarity by toggling
// the sign bit, without FP conversions or NaN canonicalization.
bool
invert (Block& b, uint64_t, void*) noexcept
{
	for (unsigned c = 0; c < b.channels; ++c) {
		for (unsigned i = 0; i < b.frames; ++i) {
			uint32_t word = bits (b.audio[c][i]) ^ 0x80000000u;
			std::memcpy (&b.audio[c][i], &word, sizeof word);
		}
	}
	return true;
}

// Fault injection only. The stalled callback deliberately retains a slot
// across late delivery and reset. The benchmark never calls this function.
bool
exercise (Block& b, uint64_t epoch, void* context) noexcept
{
	auto& f = *static_cast<Fixture*> (context);
	f.calls.store (f.calls.load () + 1);
	f.epoch.store (epoch);
	if (f.stall.load ()) {
		f.entered.store (1);
		while (f.stall.load () && !f.quit.load ()) {
			relax ();
		}
	}
	switch (f.mode.load ()) {
	case Echo: return true;
	case Reject: return false;
	case BadShape: ++b.frames; return true;
	case BadEvents: b.count = max_events + 1; return true;
	case Gain: {
		float gain = 1.f;
		unsigned j = 0;
		for (unsigned i = 0; i < b.frames; ++i) {
			while (j < b.count && b.events[j].offset == i) {
				Event& e = b.events[j++];
				if (!e.size && e.id == 1) {
					gain = e.value;
				} else if (e.size == 3 && e.midi[0] == 0x90) {
					++e.midi[1];
				}
			}
			for (unsigned c = 0; c < b.channels; ++c) {
				b.audio[c][i] *= gain;
			}
		}
		return true;
	}
	default: return false;
	}
}

void
worker (Fixture& f)
{
	Worker dsp (f.mem);
	f.pid.store (getpid ());
	while (!f.quit.load () && f.mode.load () != Invert) {
		if (!dsp.step (exercise, &f)) {
			relax ();
		}
	}
	f.timing.store (1);
	while (!f.quit.load (std::memory_order_relaxed)) {
		if (!dsp.step (invert, nullptr)) {
			relax ();
		}
	}
}

void
fill (Block& b, unsigned channels, unsigned frames, unsigned seed)
{
	b.channels = channels;
	b.frames = frames;
	b.count = 4;
	b.events[0] = {0, 7, 0.f, {0xf8, 0, 0}, 1};
	b.events[1] = {frames / 2, 1, .5f, {}, 0};
	b.events[2] = {frames / 2, 5, 0.f, {0x90, 60, 127}, 3};
	b.events[3] = {frames - 1, 1, -.25f, {}, 0};
	const uint32_t special[] = {0x80000000u, 0, 1, 0x807fffffu, 0x7f800000u, 0xff800000u, 0x7fc01234u, 0x7f800001u};
	for (unsigned c = 0; c < channels; ++c) {
		for (unsigned i = 0; i < frames; ++i) {
			seed = 1664525u * seed + 1013904223u;
			uint32_t word = i < 8 ? special[(i + c) % 8] : seed;
			std::memcpy (&b.audio[c][i], &word, sizeof word);
		}
	}
}

void
compare (Block const& a, Block const& b)
{
	CHECK (valid (a) && valid (b));
	CHECK (a.frames == b.frames && a.channels == b.channels && a.count == b.count);
	CHECK (!std::memcmp (a.events, b.events, a.count * sizeof (Event)));
	for (unsigned c = 0; c < a.channels; ++c) {
		CHECK (!std::memcmp (a.audio[c], b.audio[c], a.frames * sizeof (float)));
	}
}

void
functional (Fixture& f, Client& client)
{
	Block in {}, out {}, direct {};
	CHECK (client.pop (out) == Pop::Empty && !client.ready ());
	for (auto& s : f.mem.slots) {
		CHECK (uintptr_t (&s) % alignment == 0);
		for (auto& plane : s.block.audio) {
			CHECK (uintptr_t (plane) % alignment == 0);
		}
	}
	for (unsigned c : {1u, 2u, 6u}) {
		for (unsigned n : {64u, 128u, 256u, 1024u, 1u, 17u, 513u, 1023u}) {
			for (unsigned i = 0; i < capacity; ++i) {
				fill (in, c, n, 91 + i);
				CHECK (client.push (in) == Push::Sent);
			}
			CHECK (client.push (in) == Push::NoSpace);
			for (unsigned i = 0; i < capacity; ++i) {
				fill (in, c, n, 91 + i);
				copy_block (direct, in);
				compare (direct, in);
				await ([&] { return client.ready (); });
				CHECK (client.pop (out) == Pop::Wet);
				compare (out, direct);
			}
		}
	}
	// Vary both shape and number of events within a single queue lap.
	auto variable = [&] (unsigned i) {
		fill (in, 1 + i % 6, 1 + i * 139, i);
		in.count = i % 2 ? max_events : 0;
		for (unsigned j = 0; j < in.count; ++j) {
			in.events[j] = {j, j, 0.f, {0xc0, uint8_t (j), 0}, 2};
		}
	};
	for (unsigned i = 0; i < capacity; ++i) {
		variable (i);
		CHECK (client.push (in) == Push::Sent);
	}
	for (unsigned i = 0; i < capacity; ++i) {
		variable (i);
		await ([&] { return client.ready (); });
		CHECK (client.pop (out) == Pop::Wet);
		compare (out, in);
	}
	// The DSP must actually apply timestamped events, including ties.
	fill (in, 6, 97, 8);
	for (auto& plane : in.audio) {
		std::fill_n (plane, in.frames, .75f);
	}
	f.mode.store (Gain);
	CHECK (client.push (in) == Push::Sent);
	await ([&] { return client.ready (); });
	CHECK (client.pop (out) == Pop::Wet);
	CHECK (out.events[2].midi[1] == 61 && out.events[2].offset == 48);
	for (unsigned c = 0; c < in.channels; ++c) {
		for (unsigned i = 0; i < in.frames; ++i) {
			CHECK (out.audio[c][i] == (i < 48 ? .75f : i < 96 ? .375f : -.1875f));
		}
	}
	for (Mode mode : {Reject, BadShape, BadEvents}) {
		f.mode.store (mode);
		CHECK (client.push (in) == Push::Sent);
		await ([&] { return client.ready (); });
		CHECK (client.pop (out) == Pop::Rejected);
		compare (out, in);
	}
	for (int error = 0; error < 9; ++error) {
		auto bad = in;
		switch (error) {
		case 0: bad.frames = 0; break;
		case 1: bad.channels = 0; break;
		case 2: bad.frames = max_frames + 1; break;
		case 3: bad.channels = max_channels + 1; break;
		case 4: bad.count = max_events + 1; break;
		case 5: bad.events[2].offset = 0; break;
		case 6: bad.events[3].offset = bad.frames; break;
		case 7: bad.events[2].size = 4; break;
		case 8: bad.events[1].value = std::numeric_limits<float>::infinity (); break;
		}
		CHECK (client.push (bad) == Push::Invalid && !client.pending ());
	}

	// Hold the oldest slot inside the child. No deadline, even with a full ring,
	// may block until the fault is released by this very same thread.
	f.mode.store (Gain);
	auto const before = f.calls.load ();
	f.stall.store (1);
	for (unsigned i = 0; i < capacity; ++i) {
		in.audio[0][96] = .25f + i;
		CHECK (client.push (in) == Push::Sent);
	}
	await ([&] { return f.entered.load (); });
	for (unsigned i = 0; i < capacity; ++i) {
		in.audio[0][96] = .25f + i;
		CHECK (client.pop (out) == Pop::Late);
		compare (in, out);
	}
	CHECK (client.push (in) == Push::DryOnly);
	CHECK (client.pop (out) == Pop::Full);
	compare (in, out);
	f.stall.store (0);
	await ([&] { return f.mem.done.load () == f.mem.sent.load (); });
	CHECK (client.pop (out) == Pop::Empty);
	CHECK (f.calls.load () == before + 1); // expired queued MIDI was not replayed
	in.audio[0][96] = .25f;
	CHECK (client.push (in) == Push::Sent);
	await ([&] { return client.ready (); });
	CHECK (client.pop (out) == Pop::Wet && out.audio[0][96] == -.0625f);

	// Reset with one old block executing and two old blocks waiting.
	f.entered.store (0);
	f.stall.store (1);
	auto calls = f.calls.load ();
	for (int i = 0; i < 3; ++i) {
		CHECK (client.push (in) == Push::Sent);
	}
	await ([&] { return f.entered.load (); });
	client.reset ();
	CHECK (client.generation () == 2 && client.pop (out) == Pop::Empty);
	in.audio[0][96] = .5f;
	CHECK (client.push (in) == Push::Sent && !client.ready ());
	f.stall.store (0);
	await ([&] { return client.ready (); });
	CHECK (client.pop (out) == Pop::Wet && out.audio[0][96] == -.125f);
	CHECK (f.epoch.load () == 2 && f.calls.load () == calls + 2);

	// Corrupt already returned metadata as an independent negative control.
	for (bool generation : {false, true}) {
		auto seq = f.mem.sent.load ();
		CHECK (client.push (in) == Push::Sent);
		await ([&] { return client.ready (); });
		auto& slot = f.mem.slots[seq % capacity];
		++(generation ? slot.generation : slot.sequence);
		CHECK (client.pop (out) == Pop::Rejected);
		compare (out, in);
	}
	std::fprintf (stderr, "PASS two processes, 12 profiles, variable blocks, events, wrap, late/full/reset, rejected replies\n");
}

// A caller can impose the lab/bridge deadline: four 256-frame packets.
// The supervisor blocks DSP for the first 16 submissions, then lets it
// finish each new request before the next simulated clock edge.
void
pipeline (Fixture& f, Client& client)
{
	constexpr unsigned delay = 4;
	Block in {}, out {};
	in.channels = 2;
	in.frames = 256;
	in.count = 2;
	in.events[0] = {0, 1, .5f, {}, 0};
	f.mode.store (Gain);
	f.entered.store (0);
	f.stall.store (1);
	auto impulse = [] (unsigned n) { return n * 73 % 256; };
	for (unsigned tick = 0; tick < 32 + delay; ++tick) {
		if (tick == 16) {
			f.stall.store (0);
			await ([&] { return f.mem.done.load () == f.mem.sent.load (); });
		}
		if (tick >= delay) {
			unsigned const n = tick - delay;
			auto status = client.pop (out);
			CHECK (status == (n < capacity ? Pop::Late : n < 16 ? Pop::Full : Pop::Wet));
			CHECK (out.count == 2 && out.events[1].offset == impulse (n));
			CHECK (out.events[1].midi[1] == (n < 16 ? 60 : 61));
			for (unsigned i = 0; i < 256; ++i) {
				float value = i == impulse (n) ? (n + 1) * (n < 16 ? 1.f : .5f) : 0.f;
				CHECK (out.audio[0][i] == value && out.audio[1][i] == -value);
			}
		}
		if (tick < 32) {
			in.events[1] = {impulse (tick), 0, 0.f, {0x90, 60, 127}, 3};
			in.audio[0][impulse (tick)] = float (tick + 1);
			in.audio[1][impulse (tick)] = -float (tick + 1);
			CHECK (client.push (in) == (tick >= capacity && tick < 16 ? Push::DryOnly : Push::Sent));
			in.audio[0][impulse (tick)] = in.audio[1][impulse (tick)] = 0.f;
			if (!tick) {
				await ([&] { return f.entered.load (); });
			} else if (tick >= 16) {
				await ([&] { return f.mem.done.load () == f.mem.sent.load (); });
			}
		}
	}
	CHECK (!client.pending ());
	std::fprintf (stderr, "PASS delay 1024 frames, 8 late + 8 full + 16 wet, MIDI aligned\n");
}

uint64_t
ns (Clock::time_point start, Clock::time_point end)
{
	return std::chrono::duration_cast<std::chrono::nanoseconds> (end - start).count ();
}

void
report (unsigned channels, unsigned frames, char const* path, std::vector<uint64_t>& times)
{
	std::sort (times.begin (), times.end ());
	auto rank = [&] (size_t pct) { return times[(times.size () * pct + 99) / 100 - 1]; };
	std::printf ("%u,%u,%zu,%s,%llu,%llu,%llu\n", channels, frames, times.size (), path,
	             (unsigned long long)rank (50), (unsigned long long)rank (95), (unsigned long long)rank (99));
}

// Even after reaping the child, subsequent callbacks have a bounded
// path and deliver the right dry block, including its MIDI and parameters.
void
disconnected (Client& client)
{
	Block io {}, saved {};
	client.reset ();
	for (unsigned i = 0; i < capacity * 3; ++i) {
		fill (io, 1 + i % 6, 1 + 43 * i, i);
		copy_block (saved, io);
		CHECK (client.push (io) == (i < capacity ? Push::Sent : Push::DryOnly));
		std::memset (&io, 0, sizeof io);
		CHECK (client.pop (io) == (i < capacity ? Pop::Late : Pop::Full));
		compare (io, saved);
	}
	std::fprintf (stderr, "PASS disconnected dry, in-place variable blocks\n");
}

void
profile (Fixture& f, Client& client, unsigned iterations)
{
	f.mode.store (Invert);
	await ([&] { return f.timing.load (); });
	std::puts ("channels,frames,blocks,path,p50_ns,p95_ns,p99_ns");
	std::vector<uint64_t> direct (iterations), local (iterations), host (iterations), roundtrip (iterations);
	Block input {}, copied {}, reference {}, output {};
	for (unsigned c : {1u, 2u, 6u}) {
		for (unsigned n : {64u, 128u, 256u, 1024u}) {
			fill (input, c, n, 137);
			for (unsigned i = 0; i < iterations + 8; ++i) {
				input.audio[0][n - 1] = float (i);
				auto a = Clock::now ();
				copy_block (copied, input);
				auto b = Clock::now ();
				copy_block (reference, input);
				invert (reference, 0, nullptr);
				auto d = Clock::now ();
				auto sent = client.push (input);
				auto e = Clock::now ();
				CHECK (sent == Push::Sent);
				// Test coordinator only. Exactly one outstanding job.
				// No spin, syscall or clock inside Client::push/pop.
				while (!client.ready ()) {
					relax ();
				}
				auto g = Clock::now ();
				auto received = client.pop (output);
				auto h = Clock::now ();
				CHECK (received == Pop::Wet);
				if (i >= 8) {
					direct[i - 8] = ns (a, b);
					local[i - 8] = ns (b, d);
					host[i - 8] = ns (d, e) + ns (g, h);
					roundtrip[i - 8] = ns (d, h);
				}
				compare (input, copied);
				compare (output, reference);
				for (unsigned ch = 0; ch < c; ++ch) {
					for (unsigned t = 0; t < n; ++t) {
						CHECK ((bits (output.audio[ch][t]) ^ bits (input.audio[ch][t])) == 0x80000000u);
					}
				}
			}
			report (c, n, "copy", direct);
			report (c, n, "copy_invert", local);
			report (c, n, "ipc_client", host);
			report (c, n, "ipc_roundtrip", roundtrip);
		}
	}
}
} // namespace

int
main (int argc, char** argv)
{
	CHECK (argc == 2);
	char* end = nullptr;
	auto iterations = std::strtoul (argv[1], &end, 10);
	CHECK (!*end && iterations > 0 && iterations <= 1000000);
	void* map = mmap (nullptr, sizeof (Fixture), PROT_READ | PROT_WRITE, MAP_ANONYMOUS | MAP_SHARED, -1, 0);
	CHECK (map != MAP_FAILED);
	// Construct atomics once, before fork. Pre-touch the shared pages.
	std::memset (map, 0, sizeof (Fixture));
	auto& f = *new (map) Fixture;
	auto parent = getpid ();
	pid_t child = fork ();
	CHECK (child >= 0);
	if (!child) {
		if (prctl (PR_SET_PDEATHSIG, SIGKILL) || getppid () != parent) {
			_exit (2);
		}
		worker (f);
		_exit (0);
	}
	await ([&] { return f.pid.load (); });
	CHECK (f.pid.load () == uint64_t (child) && parent != child);
	std::fprintf (stderr, "parent=%d child=%d shared=%zu slot=%zu client=%zu bytes\n",
	              parent, child, sizeof (Shared), sizeof (Slot), sizeof (Client));
	Client client (f.mem);
	functional (f, client);
	pipeline (f, client);
	profile (f, client, iterations);
	f.quit.store (1);
	int status;
	CHECK (waitpid (child, &status, 0) == child && WIFEXITED (status) && !WEXITSTATUS (status));
	disconnected (client);
	f.~Fixture ();
	CHECK (!munmap (map, sizeof (Fixture)));
	return 0;
}
