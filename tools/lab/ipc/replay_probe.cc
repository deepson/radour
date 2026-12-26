// SPDX-License-Identifier: GPL-3.0-or-later
#include "checkpoint_fixture.h"
#include "replay_block.h"

namespace {
using namespace LabRecovery;

struct Plan {
	unsigned n[4], start[5] {};
	explicit Plan (unsigned quantum)
	{
		unsigned varying[] = {31, 127, 17, 1};
		for (unsigned b = 0; b < 4; ++b) {
			n[b] = quantum ? quantum : varying[b];
			start[b + 1] = start[b] + n[b];
		}
	}
	Transport clock (unsigned b) const
	{
		return {start[b], 48000, 120, start[b] / 24000., 4, 4, true, false};
	}
};

float source (unsigned i, unsigned ch)
{
	return float (int ((23 * i + 71 * ch) % 509) - 254) / 512.f;
}
float side (unsigned i, unsigned ch)
{
	return float (1 + (19 * i + 13 * ch) % 127) / (ch ? -256.f : 256.f);
}

// Independent automation queues, CC1 and an ordered Note Off/On pair at
// the last sample. The next block begins with the newly held note.
bool prepare (Client& c, Plan const& p, unsigned block, uint64_t ticket, Grant& g)
{
	unsigned n = p.n[block];
	if (c.reserve (ticket, p.clock (block), n, g) != Status::Ok) return false;
	auto& in = g.input;
	for (unsigned ch = 0; ch < 2; ++ch) {
		for (unsigned i = 0; i < n; ++i) {
			in.audio->audio[ch][i] = source (p.start[block] + i, ch);
			g.extra->key[ch][i] = side (p.start[block] + i, ch);
		}
	}
	switch (block) {
	case 0:
		return in.point (gain_id, 0, .5) && in.point (gain_id + 1, 0, .75) &&
		       in.midi (1, 0xb0, 1, 45) && in.midi (3, 0x92, 60, 99, 71);
	case 1:
		return in.point (gain_id, 0, .25) && in.point (gain_id, n / 2, .875) &&
		       in.point (gain_id, n - 1, .625) && in.point (gain_id + 1, 1, .125) &&
		       in.point (gain_id + 1, n / 2, .375) && in.point (gain_id + 1, n - 1, .5) &&
		       in.midi (0, 0x82, 60, 46, 71) && in.midi (n / 2, 0x92, 61, 110, 72) &&
		       in.midi (n - 1, 0x82, 61, 7, 72) && in.midi (n - 1, 0x92, 63, 117, 73) &&
		       in.midi (1, 0xb0, 1, 22) && in.midi (n / 2, 0xb0, 1, 81) &&
		       in.midi (n - 1, 0xb0, 1, 103);
	case 2:
		return in.midi (n - 1, 0x82, 63, 0, 73);
	default: return true;
	}
}

void check_events (Bank const& out, unsigned b, unsigned n, unsigned through)
{
	unsigned notes = 0, lanes = 0;
	auto event = [&] (unsigned i, Kind kind, int id, unsigned pitch, unsigned velocity) {
		if (i > through) return;
		CHECK (notes < out.count);
		auto& e = out.notes[notes++];
		CHECK (e.offset == i && e.kind == kind && e.id == id && e.channel == 2 &&
		       e.key == pitch && e.value == velocity / 127.f);
	};
	auto lane = [&] (unsigned id, std::initializer_list<std::pair<unsigned, double>> points) {
		CHECK (lanes < out.used);
		auto& q = out.params[lanes++];
		CHECK (q.id == id);
		unsigned cursor = 0;
		for (auto point : points) {
			if (point.first > through) break;
			CHECK (cursor < q.count && q.offsets[cursor] == point.first && q.values[cursor] == point.second);
			++cursor;
		}
		CHECK (cursor == q.count);
	};
	if (b == 0) {
		event (3, Kind::On, 71, 60, 99);
		lane (gain_id, {{0, .5}});
		lane (gain_id + 1, {{0, .75}});
		lane (cc_base + 1, {{1, 45 / 127.}});
	} else if (b == 1) {
		event (0, Kind::Off, 71, 60, 46);
		event (n / 2, Kind::On, 72, 61, 110);
		event (n - 1, Kind::Off, 72, 61, 7);
		event (n - 1, Kind::On, 73, 63, 117);
		lane (gain_id, {{0, .25}, {n / 2, .875}, {n - 1, .625}});
		lane (gain_id + 1, {{1, .125}, {n / 2, .375}, {n - 1, .5}});
		lane (cc_base + 1, {{1, 22 / 127.}, {n / 2, 81 / 127.}, {n - 1, 103 / 127.}});
	} else if (b == 2) event (n - 1, Kind::Off, 73, 63, 0);
	CHECK (notes == out.count && lanes == out.used);
}

// Closed-form control schedule plus two recurrences independent of the
// processors and the IPC event queues.
struct Reference {
	float pcm[4][2][max_frames] {};
	Snapshot before {}, after {}, end {};
	explicit Reference (Plan const& p)
	{
		for (unsigned ch = 0; ch < 2; ++ch) {
			float h0 = 0, h1 = 0;
			for (unsigned b = 0; b < 4; ++b) {
				auto n = p.n[b];
				for (unsigned i = 0; i < n; ++i) {
					float a = .625f, z = .5f, depth = float (103 / 127.);
					bool held = b == 2 && i < n - 1;
					if (!b) {
						a = .5f;
						z = .75f;
						depth = float (45 / 127.);
						held = i >= 3;
					} else if (b == 1 && i != n - 1) {
						a = i < n / 2 ? .25f : .875f;
						z = !i ? .75f : i < n / 2 ? .125f : .375f;
						depth = float (81 / 127.);
						held = i >= n / 2;
					} else if (b == 1) held = true;
					unsigned pos = p.start[b] + i;
					float key = held ? side (pos, ch) * depth : 0.f;
					h0 = source (pos, ch) * a + key + h0 * .625f;
					h1 = h0 * z + key - h1 * .375f;
					pcm[b][ch][i] = h1;
				}
			}
		}
	}

	void check (Client& client, uint64_t ticket, Plan const& p, unsigned block) const
	{
		await ([&] { return client.ready (); }); // test synchronization only
		Completion done;
		CHECK (done.collect (client, ticket) && done.probes == 1);
		unsigned n = p.n[block];
		check_events (*done.reply.output.bank, block, n, n - 1);
		auto& aux = *done.reply.extra;
		CHECK (!aux.silence && aux.ticket == ticket);
		for (unsigned j = 0; j < done.reply.output.bank->count; ++j) {
			auto offset = done.reply.output.bank->notes[j].offset;
			auto expected = p.clock (block).ppq + offset * 120. / (60. * 48000.);
			CHECK ((aux.result.present & (uint64_t (1) << j)) && aux.result.record[j].ppq == expected);
		}
		for (unsigned ch = 0; ch < 2; ++ch) {
			CHECK (!std::memcmp (done.plane (ch), pcm[block][ch], n * sizeof (float)));
			for (unsigned i = 0; i < n; ++i) {
				float key = side (p.start[block] + i, ch);
				CHECK (aux.key[ch][i] == key && aux.tap[ch][i] == key);
			}
		}
	}

	void uninterrupted (Plan const& p)
	{
		Host h;
		Client c (h.page->audio, 2);
		Snapshot state {};
		for (unsigned b = 0; b < 4; ++b) {
			Grant g;
			CHECK (prepare (c, p, b, b + 1, g) && c.commit (b + 1) == Status::Ok);
			check (c, b + 1, p, b);
			save (h.page->control, {b + 1, b + 1, p.start[b + 1]}, state);
			if (b == 0) before = state;
			if (b == 1) after = state;
			if (b == 3) end = state;
		}
	}
};

void compare_state (Snapshot const& got, Snapshot const& expected)
{
	CHECK (got.at.next_sample == expected.at.next_sample);
	for (unsigned j = 0; j < 2; ++j) {
		CHECK (got.parts[j].size == 28 && got.parts[j].size == expected.parts[j].size);
		CHECK (!std::memcmp (got.parts[j].bytes, expected.parts[j].bytes, got.parts[j].size));
	}
}

// A dead worker never signals done. This covers the complete failed
// submission and detachment under the existing syscall and allocation guards.
bool no_worker ()
{
	Shared shared {};
	Client c (shared, 2);
	Plan p (1024);
	Snapshot stub {};
	stub.at = {1, 1, p.start[1]}; // no restore in this callback-only exercise
	Grant g;
	ReplayBlock retained;
	Completion result;
	measuring = true;
	bool ok = prepare (c, p, 1, 2, g) &&
	          retained.publish (c, stub, 2, p.clock (1), g) && !result.collect (c, 2);
	measuring = false;
	return ok && result.probes == budget && !allocations && result.panic.count == 48;
}

void scenario (Plan const& p, unsigned quantum, Reference const& ref, unsigned slot, unsigned cut, bool delay)
{
	Host old;
	auto& page = *old.page;
	Client c (page.audio, 2);
	Grant g;
	CHECK (prepare (c, p, 0, 1, g) && c.commit (1) == Status::Ok);
	ref.check (c, 1, p, 0);
	Snapshot state {};
	Boundary base {1, 1, p.start[1]};
	save (page.control, base, state);
	compare_state (state, ref.before);

	// Publication of the block also publishes the fault coordinates.
	auto& fault = page.cut;
	fault.position = p.start[1] + cut;
	fault.slot = slot;
	fault.delay = delay;
	ReplayBlock retained;
	Completion result;
	measuring = true;
	bool sent = prepare (c, p, 1, 2, g) && retained.publish (c, state, 2, p.clock (1), g);
	measuring = false;
	CHECK (sent && !allocations);
	await ([&] { return fault.reached.load (std::memory_order_acquire); });
	// No control-plane call or wait for the worker within collect().
	measuring = true;
	bool wet = result.collect (c, 2);
	measuring = false;
	CHECK (!wet && result.probes == budget && !allocations);
	CHECK (!result.reply.output.audio && !result.reply.output.bank && !result.reply.extra);
	CHECK (result.panic.count == 48);
	for (unsigned i = 0; i < 48; ++i) {
		constexpr unsigned keys[] = {64, 123, 120};
		auto& e = result.panic.notes[i];
		CHECK (e.kind == Kind::CC && e.channel == i / 3 && e.key == keys[i % 3] && !e.offset && !e.value);
	}
	for (unsigned ch = 0; ch < 2; ++ch)
		for (unsigned i = 0; i < p.n[1]; ++i) CHECK (result.plane (ch)[i] == 0.f);
	CHECK (page.control.ack.load () == 1 && state.valid (base));
	CHECK (page.audio.main.ring.done.load () == 1);
	if (!delay) {
		old.reap (74);
		// Forensics only, after waitpid. Never expose the uncommitted
		// samples to the client, even when the last sample was written.
		auto& rejected = page.audio.main.packets[1].output;
		if (slot == 1) {
			check_events (rejected, 1, p.n[1], cut);
			auto& b = page.audio.main.ring.slots[1].block;
			for (unsigned ch = 0; ch < 2; ++ch) {
				CHECK (!std::memcmp (b.audio[ch], ref.pcm[1][ch], (cut + 1) * sizeof (float)));
				if (cut + 1 < p.n[1]) CHECK (b.audio[ch][cut + 1] == source (p.start[1] + cut + 1, ch));
			}
		} else CHECK (!rejected.count && !rejected.used);
	}

	Host replacement (&state, base);
	CHECK (c.attach (replacement.page->audio));
	Snapshot unrelated = state;
	unrelated.parts[0].bytes[8] ^= 1;
	unrelated.crc = unrelated.checksum ();
	CHECK (unrelated.valid (base) && !retained.resubmit (c, unrelated, 3));
	CHECK (!retained.resubmit (c, ref.after, 3) && !retained.resubmit (c, state, 2));
	CHECK (replacement.page->audio.main.ring.sent.load () == 0);
	CHECK (retained.resubmit (c, state, 3));
	if (delay) {
		// Force publication from the expired worker while its replacement
		// has a live ticket. Only the replacement's storage may be observed.
		fault.resume.store (1, std::memory_order_release);
		await ([&] { return page.audio.main.ring.done.load () == 2; });
		CHECK (page.audio.main.ring.slots[1].success && page.audio.main.packets[1].ticket == 2);
		CHECK (page.audio.main.ring.slots[1].generation != page.audio.main.ring.generation.load ());
	}
	// The catch-up block has no public consumer. Inspect its result only
	// in the test, then resume on the next input without duplicate events.
	ref.check (c, 3, p, 1);
	CHECK (!retained.resubmit (c, state, 4));
	CHECK (replacement.page->audio.main.ring.sent.load () == 1);
	save (replacement.page->control, {2, 3, p.start[2]}, state);
	compare_state (state, ref.after);
	for (unsigned b = 2; b < 4; ++b) {
		CHECK (prepare (c, p, b, b + 2, g) && c.commit (b + 2) == Status::Ok);
		ref.check (c, b + 2, p, b);
	}
	save (replacement.page->control, {3, 5, p.start[4]}, state);
	compare_state (state, ref.end);
	std::printf ("%u,%u,%s,%u,%u,%u,%u,%u,%zu\n", quantum, slot, delay ? "late" : "exit",
	             cut, result.probes, p.n[1], p.n[2] + p.n[3], allocations, sizeof (ReplayBlock));
}
} // namespace

int main ()
{
	check_callback_filter (no_worker);
	std::puts ("quantum,processor,fault,offset,probes,replay_frames,resumed_frames,allocations,retained_bytes");
	for (unsigned quantum : {32u, 64u, 128u, 256u, 1024u, 0u}) {
		Plan p (quantum);
		Reference ref (p);
		ref.uninterrupted (p);
		for (unsigned stage : {0u, 1u})
			for (unsigned cut : {0u, 1u, p.n[1] / 2, p.n[1] - 1})
				for (bool delay : {false, true}) scenario (p, quantum, ref, stage, cut, delay);
	}
	int status;
	CHECK (waitpid (-1, &status, WNOHANG) == -1 && errno == ECHILD);
	std::fprintf (stderr, "PASS exact PCM, sidechain, automation, MIDI, private replay and late-worker exclusion\n");
}
