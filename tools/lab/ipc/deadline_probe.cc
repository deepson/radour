// SPDX-License-Identifier: GPL-3.0-or-later
#include "vst_fixture.h"
#include "deadline_client.h"
#include "callback_guard.h"

#include <optional>

namespace {
using namespace LabFixture;
using namespace LabDeadline;
enum class Path { Sync, Bounded, Pipeline };
enum class Action { Plain, On, Off };
constexpr char const* paths[] = {"sync", "bounded", "pipeline"};
static_assert (sizeof (Group) < 112 * 1024);

template<typename Call>
auto tracked (Call f)
{
	measuring = true;
	auto result = f ();
	measuring = false;
	CHECK (allocations == 0);
	return result;
}

Transport clock_at (int64_t sample)
{
	return {sample, 48000, 120, sample / 24000., 4, 4, true, false};
}

float source (unsigned t, unsigned lane, unsigned c, unsigned i)
{
	return (int ((t * 13 + lane * 19 + c * 23 + i * 5) % 127) - 63) / 128.f;
}

struct Rig {
	unsigned count, n;
	std::optional<Host> hosts[max_hosts];
	std::optional<Sender> senders[max_hosts];
	Port ports[max_hosts] {};
	std::optional<Group> group;
	Payload in[max_hosts] {};
	Rendered out[max_hosts] {};

	Rig (unsigned lanes, unsigned frames, bool instrument = false) : count (lanes), n (frames)
	{
		for (unsigned j = 0; j < count; ++j) {
			auto& h = hosts[j].emplace ();
			ports[j] = {&senders[j].emplace (h.page->bus), instrument || j % 2 == 1};
		}
		group.emplace (ports, count, n);
	}

	void fill (unsigned t, Action action)
	{
		for (unsigned j = 0; j < count; ++j) {
			auto& b = in[j].audio;
			b.frames = n;
			b.channels = 2;
			b.count = 0;
			for (unsigned c = 0; c < 2; ++c) {
				for (unsigned i = 0; i < n; ++i) b.audio[c][i] = source (t, j, c, i);
			}
			Input w {&b, &in[j].events};
			w.bank->clear ();
			CHECK (w.point (gain_id, 0, .5) && w.point (gain_id, n / 2, .25));
			if (action != Action::Plain) {
				auto on = action == Action::On;
				CHECK (w.midi (on ? 1 : n - 1, (on ? 0x90 : 0x80) + j, 60 + j, on ? 127 : 0, 100 + j));
			}
		}
	}

	void begin (unsigned t, Action a)
	{
		fill (t, a);
		CHECK (tracked ([&] { return group->begin (clock_at (t * n), in); }));
	}

	Result tick (Mode mode, unsigned t, Action a, bool bypass = false, unsigned budget = max_polls)
	{
		fill (t, a);
		return tracked ([&] { return group->tick (mode, clock_at (t * n), in, bypass, out, budget); });
	}

	Result collect (unsigned budget = max_polls)
	{
		return tracked ([&] { return group->collect (out, budget); });
	}

	void ready (unsigned except = max_hosts)
	{
		for (unsigned j = 0; j < count; ++j) {
			if (j != except) await ([&] { return senders[j]->ready (); });
		}
	}

	void hold (unsigned lane)
	{
		hosts[lane]->page->entered.store (0);
		hosts[lane]->page->hold.store (1);
	}

	void entered (unsigned lane)
	{
		await ([&] { return hosts[lane]->page->entered.load (); });
		ready (lane);
	}

	void release (unsigned lane) { hosts[lane]->page->hold.store (0); }

	void drain ()
	{
		for (unsigned j = 0; j < count; ++j) {
			auto& r = hosts[j]->page->bus.ring;
			await ([&] { return r.done.load () == r.sent.load (); });
		}
	}

	// Verify every sample against the due input, never the input just posted.
	void verify (Result r, Outcome expected, unsigned t, Action a, bool explicit_off = false)
	{
		CHECK (r.outcome == expected && r.probes <= max_polls);
		bool prime = expected == Outcome::Priming;
		bool wet = expected == Outcome::Wet;
		CHECK (prime ? r.ticket == 0 : r.ticket && r.sample == int64_t (t * n));
		for (unsigned j = 0; j < count; ++j) {
			auto& data = out[j].data;
			auto& b = data.audio;
			CHECK (b.frames == n && b.channels == 2 && !b.count);
			CHECK (data.events.count == unsigned (wet && a != Action::Plain));
			CHECK (data.events.used == unsigned (wet));
			if (wet) {
				auto& q = data.events.params[0];
				CHECK (q.id == gain_id && q.count == 2 && !q.offsets[0] && q.offsets[1] == n / 2 &&
				       q.values[0] == .5 && q.values[1] == .25);
				if (a != Action::Plain) {
					auto& e = data.events.notes[0];
					CHECK (e.kind == (a == Action::On ? Kind::On : Kind::Off) &&
					       e.offset == (a == Action::On ? 1 : n - 1) && e.id == int (100 + j));
				}
			}
			auto& safety = out[j].release;
			if (explicit_off) {
				CHECK (safety.count == 49 && safety.valid (1, false));
				auto& off = safety.notes[48];
				CHECK (off.kind == Kind::Off && off.key == 60 + j && off.id == int (100 + j) &&
				       off.channel == j && !off.offset && !off.value);
			} else {
				CHECK (safety.count == 0 || safety.count == 48);
			}
			for (unsigned c = 0; c < 2; ++c) {
				for (unsigned i = 0; i < n; ++i) {
					float x = source (t, j, c, i);
					if (wet) {
						x *= i < n / 2 ? .5f : .25f;
						if ((a == Action::On && i >= 1) || (a == Action::Off && i + 1 < n)) x += 1.f;
					} else if (prime || ports[j].instrument) x = 0.f;
					CHECK (!std::memcmp (&x, &b.audio[c][i], sizeof x));
				}
			}
		}
	}
};

// Barrier-controlled comparison, independent of OS scheduling. Only the
// non-RT reference waits for the withheld DSP after the poll budget.
void compare (Path path, unsigned count, unsigned frames)
{
	Rig r (count, frames);
	auto victim = count - 1;
	auto pipeline = path == Path::Pipeline;
	if (pipeline) {
		auto prime = r.tick (Mode::Pipeline, 1, Action::On);
		r.verify (prime, Outcome::Priming, 0, Action::Plain);
	} else {
		r.begin (1, Action::On);
	}
	r.ready ();
	r.hold (victim);
	auto first = pipeline ? r.tick (Mode::Pipeline, 2, Action::Off) : r.collect ();
	CHECK (first.ticket == 1 && first.epoch == 1 && first.probes == count);
	r.verify (first, Outcome::Wet, 1, Action::On);
	if (!pipeline) r.begin (2, Action::Off);
	r.entered (victim);
	unsigned extra_wait = 0;
	if (path == Path::Sync) {
		// The DSP has consumed the note-off but has not committed its reply.
		for (; extra_wait <= max_polls; ++extra_wait) CHECK (!r.senders[victim]->ready ());
		r.release (victim);
		r.ready ();
	}
	auto second = pipeline ? r.tick (Mode::Pipeline, 3, Action::Plain) : r.collect ();
	bool fallback = path != Path::Sync;
	CHECK (second.ticket == 2 && second.epoch == 1);
	CHECK (second.probes == (path == Path::Bounded ? max_polls : count));
	r.verify (second, fallback ? Outcome::Deadline : Outcome::Wet, 2, Action::Off, fallback);
	if (fallback) r.release (victim);
	if (!pipeline) r.begin (3, Action::Plain);
	r.ready ();
	auto third = pipeline ? r.tick (Mode::Pipeline, 4, Action::Plain) : r.collect ();
	r.verify (third, Outcome::Wet, 3, Action::Plain);
	CHECK (third.ticket == 3 && third.epoch == (fallback ? 2u : 1u));
	if (pipeline) {
		r.ready ();
		auto tail = r.collect (count);
		r.verify (tail, Outcome::Wet, 4, Action::Plain);
	}
	auto latency = r.group->latency (pipeline ? Mode::Pipeline : Mode::Immediate);
	CHECK (latency == (pipeline ? frames : 0));
	std::printf ("%s,%u,%u,%u,%u,%u,%u,%s,%u,%llu,%u,%zu\n", paths[unsigned (path)], count, frames,
	             latency, first.probes, second.probes, extra_wait, fallback ? "fallback" : "wet",
	             fallback ? count : 0, (unsigned long long)third.epoch, allocations, sizeof (Group));
}

void adversarial (unsigned count, bool instrument)
{
	Rig r (count, 64, instrument);
	unsigned victim = count - 1;
	// Even a reply becoming ready after the last allowed observation
	// cannot rescue an incomplete set. Probe counts are group-wide.
	r.begin (1, Action::Plain);
	r.ready ();
	auto short_budget = r.collect (count - 1);
	CHECK (short_budget.probes == count - 1);
	r.verify (short_budget, Outcome::Deadline, 1, Action::Plain);

	r.begin (2, Action::On);
	r.ready ();
	r.verify (r.collect (), Outcome::Wet, 2, Action::On);
	auto bypass = r.tick (Mode::Immediate, 3, Action::Off, true);
	CHECK (bypass.probes == 0);
	r.verify (bypass, Outcome::Bypass, 3, Action::Off, true);

	// Force stale metadata on the LAST reply, after all workers release.
	// Even preceding hosts whose replies were valid must not be audible.
	r.begin (4, Action::Plain);
	r.ready ();
	auto& bus = r.hosts[victim]->page->bus;
	auto slot = (bus.ring.done.load () - 1) % LabIPC::capacity;
	bus.packets[slot].ticket = 1;
	r.verify (r.collect (), Outcome::Rejected, 4, Action::Plain);

	r.hosts[victim]->page->reject.store (1);
	r.begin (5, Action::Plain);
	r.ready ();
	r.verify (r.collect (), Outcome::Rejected, 5, Action::Plain);
	r.hosts[victim]->page->reject.store (0);

	// Seek while an old ready reply and an old active note exist.
	r.verify (r.tick (Mode::Pipeline, 6, Action::On), Outcome::Priming, 0, Action::Plain);
	r.ready ();
	r.verify (r.tick (Mode::Pipeline, 7, Action::Off), Outcome::Wet, 6, Action::On);
	r.ready ();
	auto old = r.group->epoch ();
	auto skip = r.tick (Mode::Pipeline, 100, Action::Plain);
	CHECK (skip.epoch == old + 1);
	r.verify (skip, Outcome::Priming, 0, Action::Plain, true);
	r.ready ();
	auto due = r.tick (Mode::Pipeline, 101, Action::On);
	CHECK (due.epoch == skip.epoch);
	r.verify (due, Outcome::Wet, 100, Action::Plain);
	r.ready ();
	r.hold (victim);
	r.verify (r.tick (Mode::Pipeline, 102, Action::Off), Outcome::Wet, 101, Action::On);
	r.entered (victim);
	// Aborted DSP: reap, explicitly disconnect, then preserve due dry audio.
	r.hosts[victim]->stop (true);
	r.senders[victim]->disconnect ();
	r.verify (r.tick (Mode::Pipeline, 103, Action::Plain), Outcome::Deadline, 102, Action::Off, true);
	r.verify (r.collect (count), Outcome::Unavailable, 103, Action::Plain);
	r.hosts[victim].emplace ();
	CHECK (r.senders[victim]->attach (r.hosts[victim]->page->bus));
	r.begin (104, Action::Plain);
	r.ready ();
	r.verify (r.collect (), Outcome::Wet, 104, Action::Plain);

	// A paused worker fills the old mapping. tick itself has no wait hooks.
	r.hold (victim);
	r.begin (105, Action::On);
	r.entered (victim);
	r.verify (r.collect (), Outcome::Deadline, 105, Action::On);
	for (unsigned i = 1; i < LabIPC::capacity; ++i) {
		auto exhausted = r.tick (Mode::Immediate, 105 + i, Action::Plain, false, UINT32_MAX);
		CHECK (exhausted.probes == max_polls);
		r.verify (exhausted, Outcome::Deadline, 105 + i, Action::Plain);
	}
	auto full = r.tick (Mode::Immediate, 105 + LabIPC::capacity, Action::Plain);
	CHECK (!full.probes);
	r.verify (full, Outcome::Unavailable, 105 + LabIPC::capacity, Action::Plain);
	r.release (victim);
	r.drain ();
	r.begin (114, Action::Plain);
	r.ready ();
	r.verify (r.collect (), Outcome::Wet, 114, Action::Plain);
	CHECK (r.collect ().outcome == Outcome::Invalid);
	r.begin (115, Action::On);
	r.ready ();
	r.verify (r.collect (), Outcome::Wet, 115, Action::On);
	r.fill (116, Action::Off);
	r.in[victim].events.notes[0].offset = r.n;
	auto malformed = tracked ([&] {
		return r.group->tick (Mode::Immediate, clock_at (116 * r.n), r.in, false, r.out);
	});
	r.verify (malformed, Outcome::Rejected, 116, Action::Off, true);
	for (unsigned i = 117; i < 120; ++i) {
		r.verify (r.tick (Mode::Immediate, i, Action::Plain, true), Outcome::Bypass, i, Action::Plain);
		for (unsigned j = 0; j < count; ++j) CHECK (!r.out[j].release.count);
	}
	r.begin (120, Action::Plain);
	r.ready ();
	r.verify (r.collect (), Outcome::Wet, 120, Action::Plain);
	for (unsigned j = 0; j < count; ++j) CHECK (!r.out[j].release.count);
	// A seek before DSP publication must discard both the delayed dry
	// buffer and the held note-on. Allow the worker to finish after the seek.
	r.hold (victim);
	r.verify (r.tick (Mode::Pipeline, 121, Action::On), Outcome::Priming, 0, Action::Plain);
	r.entered (victim);
	auto before = r.group->epoch ();
	auto jumped = r.tick (Mode::Pipeline, 300, Action::Plain);
	CHECK (jumped.epoch == before + 1);
	r.verify (jumped, Outcome::Priming, 0, Action::Plain);
	r.release (victim);
	r.ready ();
	r.verify (r.tick (Mode::Pipeline, 301, Action::On), Outcome::Wet, 300, Action::Plain);
	r.ready ();
	r.verify (r.tick (Mode::Pipeline, 302, Action::Off, true), Outcome::Wet, 301, Action::On);
	r.verify (r.tick (Mode::Pipeline, 303, Action::Plain), Outcome::Bypass, 302, Action::Off, true);
	r.ready ();
	r.verify (r.collect (count), Outcome::Wet, 303, Action::Plain);

	// No preparation barrier. The OS may schedule either side first, but
	// each result must be coherent and obey the same group-wide cap.
	for (unsigned t = 304; t < 320; ++t) {
		auto immediate = r.tick (Mode::Immediate, t, Action::Plain);
		CHECK (immediate.outcome == Outcome::Wet || immediate.outcome == Outcome::Deadline ||
		       immediate.outcome == Outcome::Unavailable);
		r.verify (immediate, immediate.outcome, t, Action::Plain);
	}
	r.drain ();
	std::fprintf (stderr, "PASS %u hosts, instrument=%u, stale/reject/seek/bypass/death/reconnect/full\n", count, unsigned (instrument));
}

// No system calls allowed in the restricted child. Use the same rings
// with local workers so all completion orders are explicit.
bool callbacks ()
{
	Bus buses[max_hosts] {};
	std::optional<Sender> senders[max_hosts];
	std::optional<LabIPC::Worker> workers[max_hosts];
	Port ports[max_hosts];
	Payload in[max_hosts] {};
	Rendered out[max_hosts] {};
	for (unsigned j = 0; j < max_hosts; ++j) {
		ports[j] = {&senders[j].emplace (buses[j]), j % 2 == 1};
		workers[j].emplace (buses[j].ring);
		in[j].audio.channels = 2;
		in[j].audio.frames = 64;
	}
	Group group (ports, max_hosts, 64);
	measuring = true;
	for (unsigned t = 0; t < 20; ++t) {
		auto at = clock_at (t * 64);
		for (unsigned j = 0; j < max_hosts; ++j) {
			Input w {&in[j].audio, &in[j].events};
			w.bank->clear ();
			if (!w.point (gain_id, 0, t / 32.) || !w.midi (63, 0x90, 60 + j, 127)) return false;
		}
		auto r = group.tick (Mode::Pipeline, at, in, t == 2, out);
		if (r.outcome == Outcome::Invalid || r.probes > max_hosts) return false;
		if (t < 5 || t > 14) {
			for (auto& worker : workers) {
				while (worker->step ([] (LabIPC::Block&, uint64_t, void*) noexcept { return true; }, nullptr)) {}
			}
		}
	}
	group.seek ();
	auto timeout = group.tick (Mode::Immediate, clock_at (0), in, false, out);
	measuring = false;
	return !allocations && timeout.probes == max_polls && timeout.outcome == Outcome::Deadline;
}

} // namespace

int main ()
{
	void* (*volatile allocate) (size_t) = std::malloc;
	measuring = true;
	auto p = allocate (1);
	measuring = false;
	CHECK (p && allocations == 1);
	std::free (p);
	allocations = 0;
	check_callback_filter (callbacks);
	std::puts ("policy,hosts,frames,latency_frames,first_probes,due_probes,blocked_checks,outcome,explicit_offs,recovery_epoch,allocations,group_bytes");
	for (unsigned count : {1u, 4u}) {
		for (unsigned n : {32u, 64u, 128u, 256u, 1024u}) {
			for (auto path : {Path::Sync, Path::Bounded, Path::Pipeline}) compare (path, count, n);
		}
		adversarial (count, false);
		if (count == 1) adversarial (count, true);
	}
	int status;
	CHECK (waitpid (-1, &status, WNOHANG) == -1 && errno == ECHILD);
	std::fprintf (stderr, "PASS synchronous reference, capped group probes, one-block fallback, zero allocations\n");
}
