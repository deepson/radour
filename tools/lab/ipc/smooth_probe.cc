// SPDX-License-Identifier: GPL-3.0-or-later
#include "chain_host.h"
#include "smooth_client.h"
#include "callback_guard.h"

#include <algorithm>
#include <vector>

namespace {
using namespace LabIPC;
using namespace LabChains;
static_assert (sizeof (SmoothClient) <= 104 * 1024);
static_assert (sizeof (Client) + sizeof (SmoothClient) <= 304 * 1024);

using Path = SmoothClient::Path;
using Export = SmoothClient::Export;
constexpr unsigned sizes[] = {32, 64, 128, 256, 1024};
enum class Mode { Sparse, Dense, Stall, DC, Identity, Crash };
constexpr unsigned warm = 8;
constexpr unsigned first_missing = warm;

struct Case {
	unsigned n, nodes, blocks;
	Mode mode;

	// One full ring of missed deadlines, one DryOnly, then enough good
	// ticks to cover recovery before the next pause.
	static constexpr unsigned cycle = capacity + 1 + 8;
	bool stalls () const { return mode == Mode::Stall || mode == Mode::DC || mode == Mode::Identity; }
	unsigned length () const
	{
		return warm + (stalls () ? ((blocks + capacity - 1) / capacity) * cycle : blocks);
	}
	bool missing (unsigned t) const
	{
		if (mode == Mode::Crash) return t == 3 || t == 4;
		return stalls () && t >= first_missing && t < length () && (t - first_missing) % cycle <= capacity;
	}
	bool rejected (unsigned t) const { return mode == Mode::DC && t == 6; }
	bool bypass (unsigned t) const
	{
		return (mode == Mode::DC || mode == Mode::Identity) && (t == 2 || t == 4 || t == 5);
	}

	void input (Block& b, unsigned t) const
	{
		b.frames = n;
		b.channels = 2;
		b.count = 0;
		auto param = [&] (unsigned offset, unsigned id, float value) {
			CHECK (b.count < max_events);
			b.events[b.count++] = {offset, id, value, {}, 0};
		};
		auto midi = [&] (unsigned offset) {
			CHECK (b.count < max_events);
			b.events[b.count++] = {offset, 0, 0.f, {0x90, uint8_t (t % 128), 100}, 3};
		};
		bool constant = mode == Mode::DC || mode == Mode::Identity;
		for (unsigned j = 0; j < nodes; ++j) {
			param (0, 2 * j, constant ? 1.f : (2 + (t + j) % 4) * .25f);
			param (0, 2 * j + 1, constant ? (mode == Mode::DC ? .125f : 0.f) : (j + 1) / 128.f);
		}
		if (rejected (t)) b.events[0].id = 1; // omit the first gain
		midi (0);
		if (!constant) {
			param (1, 0, .75f);
			midi (1);
			if (mode != Mode::Sparse) {
				for (unsigned j = 0; j < nodes; ++j) {
					param (7 + (n == 32 ? 2 : 3) * j, 2 * j + 1, (1 + (t + j) % 7) / 256.f);
				}
				param (n / 2 - 1, 0, .25f);
				midi (n / 2);
				for (unsigned j = 0; j < nodes; ++j) {
					param (n / 2, 2 * j, .5f);
					param (n / 2, 2 * j, (j + 1) * .25f); // same sample, last wins
				}
				// Fill the event array, including coincident offsets at 64 frames.
				auto count = max_events - b.count - 2;
				for (unsigned k = 0; k < count; ++k) {
					param (n / 2 + 1 + k * (n / 2 - 2) / count, k % (2 * nodes),
					       (1 + (k + t) % 13) / 16.f);
				}
			}
			param (n - 1, 2 * (nodes - 1), 1.25f);
		}
		midi (n - 1);
		CHECK (valid (b));
		for (unsigned c = 0; c < 2; ++c) {
			for (unsigned i = 0; i < n; ++i) {
				float x = (int ((13 * i + t * 11 + c * 71) % 127) - 63) / 128.f;
				if (mode == Mode::Identity) {
					// Distinct impulses make any timing slip observable on both paths.
					x = (i == 0 || i == n - 1 || i == n / 2 + c) ? (1 + t + c) / 64.f : 0.f;
				}
				b.audio[c][i] = mode == Mode::DC ? .25f : x;
			}
		}
	}

	Pop expected (unsigned t) const
	{
		if (t >= length ()) return Pop::Empty;
		if (rejected (t)) return Pop::Rejected;
		if (mode == Mode::Crash && missing (t)) return Pop::Late;
		if (!missing (t)) return Pop::Wet;
		return (t - first_missing) % cycle < capacity ? Pop::Late : Pop::Full;
	}

	bool dry (unsigned t) const { return missing (t) || bypass (t) || rejected (t); }

	// A sample-by-sample interpreter independent of Lane's per-node split
	// runs. Compute the cubic using integer coefficients for the reference.
	void verify (Block const& out, Pop status, unsigned tick, unsigned delay) const
	{
		CHECK (out.channels == 2 && out.frames == n);
		if (tick < delay) {
			CHECK (out.count == 0 && status == Pop::Empty);
			for (unsigned i = 0; i < n; ++i) {
				CHECK (!out.audio[0][i] && !out.audio[1][i]);
			}
			return;
		}
		unsigned const t = tick - delay;
		CHECK (status == expected (t));
		Block original;
		input (original, t);
		CHECK (out.count == original.count && !std::memcmp (out.events, original.events, out.count * sizeof (Event)));
		float controls[2 * limit] {};
		unsigned event = 0;
		for (unsigned i = 0; i < n; ++i) {
			while (event < original.count && original.events[event].offset == i) {
				auto& e = original.events[event++];
				if (!e.size) controls[e.id] = e.value;
			}
			unsigned k = 32;
			if (delay == 2) {
				unsigned const scale = n == 32 ? 2 : 1;
				if (t && dry (t - 1)) k = std::min (k, scale * i);
				if (t + 1 < length () && dry (t + 1)) k = std::min (k, scale * (n - 1 - i));
			}
			if (dry (t)) k = 0;
			float w = (k * k * (96 - 2 * k)) / 32768.f;
			for (unsigned c = 0; c < 2; ++c) {
				float const x = original.audio[c][i];
				float y = x;
				for (unsigned j = 0; j < nodes; ++j) {
					y = y * controls[2 * j] + (c ? -1.f : 1.f) * controls[2 * j + 1];
				}
				float ref = !k || mode == Mode::Identity ? x : k == 32 ? y : (1.f - w) * x + w * y;
				CHECK (!std::memcmp (&ref, &out.audio[c][i], sizeof ref));
			}
		}
		CHECK (event == original.count);
	}
};

// Execute a bounded callback sequence under a fail-closed syscall filter.
// No logging or assertions in the restricted child. Only exit_group may run.
bool
exercise_callbacks ()
{
	Shared shared;
	Client c (shared);
	Worker w (shared);
	Shared other;
	Client spare (other);
	SmoothClient driver (c, 32);
	Block in {}, out {};
	in.channels = 2;
	in.count = max_events;
	auto accept = [] (Block& b, uint64_t, void*) noexcept {
		b.audio[0][0] = 1.f;
		return true;
	};
	measuring = true;
	for (unsigned n : sizes) {
		in.frames = n;
		for (auto path : {Path::Live, Path::Smooth}) {
			if (!driver.configure (path, n)) return false;
			for (unsigned i = 0; i < 16; ++i) {
				in.events[max_events - 1].offset = n - 1;
				in.events[max_events - 1].value = float (i);
				if (!driver.tick (&in, i == 2, out).accepted) return false;
				if (i < 4 || i >= 13) {
					while (w.step (accept, nullptr)) {}
				}
			}
			if (!driver.replace_live (spare) || !driver.tick (nullptr, false, out).accepted ||
			    !driver.replace_live (c)) return false;
			driver.reset ();
		}
	}
	measuring = false;
	return !allocations;
}

// Offline coordinator only. Never count wall clock time in the live client.
bool
render (Host& h, SmoothClient& driver, Block const& input, Block& output, Clock::duration budget)
{
	if (!driver.submit (input)) return false;
	auto until = Clock::now () + budget;
	for (;;) {
		switch (driver.collect (output)) {
		case Export::Complete: return true;
		case Export::Failed: return false;
		case Export::Pending: break;
		}
		if (h.exited () || Clock::now () >= until) {
			driver.cancel ();
			return false;
		}
		sched_yield ();
	}
}

void
check_export ()
{
	Host h;
	h.start ({"export", 1, 4, 1}, 0);
	SmoothClient driver (*h.client[0], 32);
	CHECK (driver.timing ().path == Path::Live && driver.latency () == 32);
	Block in {}, out {}, sentinel {};
	sentinel.channels = 2;
	sentinel.frames = 1;
	sentinel.audio[0][0] = 123.f;
	auto unchanged = [&] { CHECK (!std::memcmp (&sentinel, &out, sizeof out)); };

	for (unsigned n : sizes) {
		Case test {n, 4, 8, Mode::Dense};
		CHECK (driver.configure (Path::Live, n));
		auto epoch = driver.timing ().generation;
		CHECK (!driver.configure (Path::Offline, 31) && !driver.configure (Path::Live, 1025));
		test.input (in, 5);
		CHECK (driver.tick (&in, false, out).status == Pop::Empty);
		CHECK (driver.configure (Path::Live, n) && driver.timing ().generation == epoch);
		CHECK (driver.configure (Path::Offline, n));
		CHECK (driver.latency () == 0 && driver.timing ().generation == epoch + 1);
		CHECK (!driver.tick (&in, true, out).accepted);

		// In-flight live result must not become the first exported audio.
		for (unsigned t = 0; t < 4; ++t) {
			test.input (in, t);
			CHECK (render (h, driver, in, out, 2s));
			test.verify (out, Pop::Wet, t, 0);
		}
		// Final short block, no padded output and no latency tail.
		Case tail {17, 4, 8, Mode::Sparse};
		tail.input (in, 4);
		CHECK (render (h, driver, in, out, 2s));
		tail.verify (out, Pop::Wet, 4, 0);

		CHECK (!kill (h.pid, SIGSTOP));
		h.wait_stopped ();
		test.input (in, 7);
		std::memcpy (&out, &sentinel, sizeof out);
		CHECK (driver.submit (in) && !driver.submit (in));
		CHECK (!driver.configure (Path::Smooth, n));
		CHECK (driver.collect (out) == Export::Pending);
		unchanged ();
		CHECK (!kill (h.pid, SIGCONT));
		h.await_reply (*h.client[0]);
		CHECK (driver.collect (out) == Export::Complete);
		test.verify (out, Pop::Wet, 7, 0);

		// Timeout cancels this epoch. Even a late completion must not leak.
		CHECK (!kill (h.pid, SIGSTOP));
		h.wait_stopped ();
		std::memcpy (&out, &sentinel, sizeof out);
		CHECK (!render (h, driver, in, out, 0ns));
		CHECK (!driver.submit (in) && driver.collect (out) == Export::Failed);
		unchanged ();
		CHECK (!kill (h.pid, SIGCONT));
		driver.reset ();
		in.events[0].id = 1; // no gain snapshot, worker rejects
		CHECK (!render (h, driver, in, out, 2s) && !driver.submit (in));
		unchanged ();

		// Full ring left over from a stopped live host at export entry.
		CHECK (driver.configure (Path::Smooth, n));
		CHECK (driver.latency () == 2 * n);
		CHECK (!kill (h.pid, SIGSTOP));
		h.wait_stopped ();
		test.input (in, 2);
		for (unsigned i = 0; i < capacity; ++i) {
			auto r = driver.tick (&in, false, out);
			CHECK (r.accepted && r.status == (i < 2 ? Pop::Empty : Pop::Late));
		}
		CHECK (driver.configure (Path::Offline, n));
		std::memcpy (&out, &sentinel, sizeof out);
		CHECK (!render (h, driver, in, out, 2s));
		unchanged ();
		CHECK (!kill (h.pid, SIGCONT));
		auto until = Clock::now () + 2s;
		auto& ring = h.page->rings[0];
		while (ring.done.load () != ring.sent.load ()) {
			CHECK (!h.exited () && Clock::now () < until);
			sched_yield ();
		}
		driver.reset ();
		CHECK (render (h, driver, in, out, 2s));
		test.verify (out, Pop::Wet, 2, 0);

		// Switch back to low latency, leaving a buffered smooth result.
		CHECK (driver.configure (Path::Smooth, n));
		CHECK (driver.tick (&in, false, out).status == Pop::Empty);
		h.await_reply (*h.client[0]);
		CHECK (driver.tick (&in, false, out).status == Pop::Empty);
		CHECK (driver.configure (Path::Live, n));
		test.input (in, 3);
		CHECK (driver.tick (&in, false, out).status == Pop::Empty && !out.count);
		h.await_reply (*h.client[0]);
		CHECK (driver.tick (nullptr, false, out).status == Pop::Wet);
		test.verify (out, Pop::Wet, 4, 1);
	}
	CHECK (driver.configure (Path::Offline, 1024));
	h.page->fault.store ((address (0, 2) << 8) | 1);
	std::memcpy (&out, &sentinel, sizeof out);
	CHECK (!render (h, driver, in, out, 2s) && h.pid == -1);
	unchanged ();
	h.stop (SIGABRT);
	std::fprintf (stderr, "PASS live/offline epochs, partial tail, delayed success, timeout, rejection, full and crash without dry export\n");
}

// Kill inside the third LADSPA instance. Two deadlines are affected:
// one already retired at the next callback and one still queued at handoff.
void
check_handoff (Path path, unsigned n)
{
	Host old, fresh;
	Layout layout {"handoff", 1, 4, 1};
	old.start (layout, 0);
	Host* active = &old;
	SmoothClient driver (*old.client[0], n, path);
	unsigned delay = path == Path::Live ? 1 : 2;
	Case test {n, 4, 4, Mode::Crash};
	Block in {}, out {};
	CHECK (!driver.replace_live (*old.client[0]));
	for (unsigned t = 0; t < test.length () + delay; ++t) {
		if (t == 3) old.page->fault.store ((address (0, 2) << 8) | 1);
		if (t == 5) {
			fresh.start (layout, 0);
			measuring = true;
			bool ok = driver.replace_live (*fresh.client[0]);
			measuring = false;
			CHECK (ok && !allocations && !old.client[0]->pending ());
			old.stop (SIGABRT); // old mapping no longer available at output time
			active = &fresh;
		}
		bool send = t < test.length ();
		if (send) test.input (in, t);
		auto result = driver.tick (send ? &in : nullptr, false, out);
		CHECK (result.accepted && driver.latency () == n * delay);
		CHECK (driver.timing ().generation == (t < 5 ? 1u : 2u));
		test.verify (out, result.status, t, delay);
		if (send && t != 4) {
			active->await_reply (*active->client[0]);
			CHECK ((active->pid == -1) == (t == 3));
		}
	}
	fresh.stop ();
}

uint64_t ns (Clock::time_point a, Clock::time_point b)
{
	return std::chrono::duration_cast<std::chrono::nanoseconds> (b - a).count ();
}

void
run (Case test, char const* name, Path path, bool compare)
{
	Host h;
	h.start ({"smooth", 1, test.nodes, 1}, 0);
	auto& client = *h.client[0];
	SmoothClient smooth (client, test.n, path);
	unsigned const delay = path == Path::Live ? 1 : 2;
	CHECK (smooth.latency () == delay * test.n);
	Block in {}, out {};
	std::vector<uint64_t> rt, elapsed;
	rt.reserve (test.blocks);
	elapsed.reserve (test.blocks);

	// Drop an outstanding request on a transport discontinuity.
	test.input (in, 101);
	measuring = true;
	auto first = smooth.tick (&in, false, out);
	smooth.reset ();
	measuring = false;
	CHECK (first.accepted && !client.pending () && client.generation () == 2);
	in.frames = test.n - 1;
	CHECK (!smooth.tick (&in, false, out).accepted && !client.pending ());
	float last[2] {};
	unsigned observed = 0;
	for (unsigned tick = 0; tick < test.length () + delay; ++tick) {
		bool send = tick < test.length ();
		if (send) test.input (in, tick);
		if (test.missing (tick) && !test.missing (tick - 1)) {
			CHECK (!kill (h.pid, SIGSTOP));
			h.wait_stopped ();
		}
		if (tick && test.missing (tick - 1) && !test.missing (tick)) {
			CHECK (!kill (h.pid, SIGCONT));
			auto& ring = h.page->rings[0];
			auto until = Clock::now () + 2s;
			while (ring.done.load () != ring.sent.load ()) {
				CHECK (!h.exited () && Clock::now () < until);
				sched_yield ();
			}
		}
		bool bypass = test.bypass (tick);
		auto start = Clock::now ();
		measuring = true;
		auto result = smooth.tick (send ? &in : nullptr, bypass, out);
		measuring = false;
		auto end = Clock::now ();
		CHECK (result.accepted && !allocations);
		if (send && !test.missing (tick)) {
			h.await_reply (client); // simulate on-time completion outside the callback
			CHECK (client.ready ());
		}
		auto done = Clock::now ();
		// Record only ticks retiring Late in timeout mode, never Full.
		bool sample = test.stalls () ? tick && test.expected (tick - 1) == Pop::Late
		                             : tick >= warm && send;
		if (sample && rt.size () < test.blocks) {
			rt.push_back (ns (start, end));
			elapsed.push_back (ns (start, done));
		}
		// The first source block has a nonzero first sample on the left.
		if (!observed && out.audio[0][0] != 0.f) observed = tick * test.n;
		CHECK (smooth.latency () == delay * test.n && smooth.timing ().generation == 2);
		test.verify (out, result.status, tick, delay);
		if (test.mode == Mode::DC && tick >= delay) {
			for (unsigned c = 0; c < 2; ++c) {
				for (unsigned i = 0; i < test.n; ++i) {
					float delta = out.audio[c][i] - last[c];
					float const bound = test.n == 32 ? .047f : .024f;
					if (tick > delay || i) CHECK (delta >= -bound && delta <= bound);
					last[c] = out.audio[c][i];
				}
			}
		}
	}
	CHECK (!client.pending () && rt.size () == test.blocks);
	CHECK (observed == smooth.latency ());
	h.stop ();
	if (!name) return;
	std::sort (rt.begin (), rt.end ());
	std::sort (elapsed.begin (), elapsed.end ());
	auto mid = (test.blocks - 1) / 2;
	if (compare) std::printf ("%s,", path == Path::Live ? "live" : "smooth");
	std::printf ("%s,%u,%u,%u,%u,%u,%zu,%u,%llu,%llu,%llu\n", name, test.nodes, test.n,
	             test.blocks, in.count, observed, sizeof (SmoothClient) + sizeof (Client),
	             allocations, (unsigned long long)rt[mid],
	             (unsigned long long)rt[(test.blocks * 99 + 99) / 100 - 1],
	             (unsigned long long)(test.stalls () ? 0 : elapsed[mid]));
}

} // namespace

int main (int argc, char** argv)
{
	CHECK (argc == 3);
	bool const compare = !std::strcmp (argv[2], "latency");
	char* end = nullptr;
	auto blocks = std::strtoul (argv[1], &end, 10);
	CHECK (blocks > 0 && blocks <= 1000000 && !*end);
	void* (*volatile allocate) (size_t) = std::malloc;
	measuring = true;
	auto p = allocate (1);
	measuring = false;
	CHECK (p && allocations == 1);
	std::free (p);
	allocations = 0;
	if (compare) {
		check_callback_filter (exercise_callbacks);
		check_export ();
		for (auto path : {Path::Live, Path::Smooth}) {
			for (unsigned n : sizes) check_handoff (path, n);
		}
		std::fprintf (stderr, "PASS live host replacement, no re-prime or stale output at all five sizes\n");
		std::printf ("path,");
	}
	std::puts ("mode,nodes,frames,blocks,events,latency_frames,client_bytes,allocations,client_p50_ns,client_p99_ns,roundtrip_p50_ns");
	for (auto path : {Path::Live, Path::Smooth}) {
		if (!compare && path == Path::Live) continue;
		for (unsigned n : sizes) {
			if (!compare && n == 32) continue;
			if (n <= 64) {
				if (path == Path::Smooth) run ({n, 4, 4, Mode::DC}, nullptr, path, compare);
				run ({n, 4, 4, Mode::Identity}, nullptr, path, compare);
			}
			for (unsigned nodes : {1u, 2u, 4u}) {
				for (auto mode : {Mode::Sparse, Mode::Dense, Mode::Stall}) {
					run ({n, nodes, unsigned (blocks), mode},
					     mode == Mode::Sparse ? "sparse" : mode == Mode::Dense ? "dense" : "timeout",
					     path, compare);
				}
			}
		}
	}
	int status;
	CHECK (waitpid (-1, &status, WNOHANG) == -1 && errno == ECHILD);
	std::fprintf (stderr, "PASS exact events, delayed impulses, DC edges, manual bypass, timeout/full/reject, recovery, reset, no client allocations\n");
}
