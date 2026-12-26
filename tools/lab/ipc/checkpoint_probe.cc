// SPDX-License-Identifier: GPL-3.0-or-later
#include "checkpoint_fixture.h"

namespace {
using namespace LabRecovery;

constexpr unsigned blocks = 8;
struct Timeline {
	unsigned size[blocks], pos[blocks + 1] {};
	explicit Timeline (unsigned n)
	{
		constexpr unsigned pattern[] = {31, 127, 17, 256, 1024, 33, 64, 1};
		for (unsigned i = 0; i < blocks; ++i) {
			size[i] = n ? n : pattern[i];
			pos[i + 1] = pos[i] + size[i];
		}
	}
};

bool submit (Client& c, Timeline const& line, unsigned block, uint64_t ticket)
{
	unsigned n = line.size[block], pos = line.pos[block];
	Transport clock {pos, 48000, 120, pos / 24000., 4, 4, true, false};
	Grant g;
	if (c.reserve (ticket, clock, n, g) != Status::Ok) return false;
	for (unsigned ch = 0; ch < 2; ++ch) {
		for (unsigned i = 0; i < n; ++i) {
			g.input.audio->audio[ch][i] = (int (((pos + i) * 31 + ch * 79) % 509) - 254) / 512.f;
			g.extra->key[ch][i] = float (1 + ((pos + i) * 19 + ch * 37) % 127) / 512.f;
		}
	}
	if (block < 2 || block == 3) {
		if (!g.input.point (gain_id, 1, (block + 1) / 8.) ||
		    !g.input.point (gain_id + 1, n - 1, (7 - block) / 8.)) return false;
	}
	if (block == 1 && !g.input.midi (n / 2, 0x90, 60, 127, 101)) return false;
	if (block == 5 && !g.input.midi (n - 1, 0x80, 60, 0, 101)) return false;
	return c.commit (ticket) == Status::Ok;
}

bool dead_callback ()
{
	Shared bus {};
	Client client (bus, 2);
	Timeline t (1024);
	Completion result;
	measuring = true;
	bool ok = submit (client, t, 1, 1) && !result.collect (client, 1);
	// A supervisor may remain unavailable for many further callbacks.
	for (unsigned i = 2; i < 34; ++i) {
		Grant g;
		if (client.reserve (i, {}, 1024, g) != Status::Disconnected || g.input.audio || g.extra ||
		    result.plane (0)[1023] != 0.f || result.plane (1)[0] != 0.f) ok = false;
	}
	measuring = false;
	return ok && !allocations && result.probes == budget && !result.reply.output.audio && result.panic.count == 48;
}

struct Reference {
	Snapshot final {};
	float pcm[blocks][2][max_frames] {};
	uint64_t hash = 0;

	void render (Client& c, Timeline const& t, unsigned block, uint64_t ticket, bool store = false)
	{
		CHECK (submit (c, t, block, ticket));
		// Synchronize only the positive fixture, outside the bounded callback.
		await ([&] { return c.ready (); });
		Completion done;
		measuring = true;
		bool ok = done.collect (c, ticket);
		measuring = false;
		CHECK (ok && !allocations && done.probes == 1);
		auto& events = *done.reply.output.bank;
		CHECK (events.count == unsigned (block == 1 || block == 5));
		if (events.count) {
			auto& note = events.notes[0];
			CHECK (note.id == 101 && note.kind == (block == 1 ? Kind::On : Kind::Off));
			CHECK (note.offset == (block == 1 ? t.size[block] / 2 : t.size[block] - 1));
		}
		CHECK (events.used == ((block < 2 || block == 3) ? 2u : 0u));
		for (unsigned ch = 0; ch < 2; ++ch) {
			auto audio = done.plane (ch);
			auto golden = pcm[block][ch];
			unsigned n = t.size[block];
			if (store) {
				std::memcpy (golden, audio, n * sizeof (float));
				for (unsigned i = 0; i < n; ++i) {
					uint32_t bits;
					std::memcpy (&bits, &audio[i], sizeof bits);
					hash = hash * 1099511628211ULL ^ bits;
				}
			} else CHECK (!std::memcmp (golden, audio, n * sizeof (float)));
		}
	}
};

void invalid_states (Snapshot const& good)
{
	auto bad = good;
	auto at = good.at;
	bad.parts[1].bytes[3] ^= 0x80;
	Host (&bad, at, Boot::Invalid);
	bad = good;
	bad.parts[0].size = limit + 1;
	Host (&bad, at, Boot::Invalid);
	bad = good;
	bad.format ^= 4;
	bad.crc = bad.checksum ();
	Host (&bad, at, Boot::Invalid);
	bad = good;
	++bad.at.next_sample;
	bad.crc = bad.checksum ();
	Host (&bad, at, Boot::Invalid);
	bad = good;
	std::swap (bad.parts[0], bad.parts[1]);
	bad.crc = bad.checksum ();
	Host (&bad, at, Boot::First);
	bad = good;
	bad.parts[1].bytes[0] ^= 1; // component version, with valid outer CRC
	bad.crc = bad.checksum ();
	Host (&bad, at, Boot::Second);
	bad = good;
	--bad.parts[1].size;
	bad.crc = bad.checksum ();
	Host (&bad, at, Boot::Second);
	bad = good;
	++bad.parts[1].size;
	bad.crc = bad.checksum ();
	Host (&bad, at, Boot::Second);
	std::fprintf (stderr, "PASS eight rejected restarts including partial setState and valid CRC with invalid payload\n");
}

void scenario (unsigned quantum, unsigned fault, Timeline const& t, Reference& ref)
{
	Host old;
	auto& page = *old.page;
	auto& box = page.control;
	Client c (page.audio, 2);
	Snapshot last {};
	uint64_t ticket = 0;
	for (unsigned i = 0; i < 2; ++i) {
		ref.render (c, t, i, ++ticket);
		save (box, {ticket, ticket, t.pos[i + 1]}, last);
	}
	Boundary at {2, 2, t.pos[2]};
	CHECK (last.valid (at));
	auto crc = last.crc;
	Completion fallback;
	if (!fault) {
		CHECK (!kill (old.child, SIGKILL));
		old.reap (-SIGKILL);
		c.disconnect ();
	} else {
		ref.render (c, t, 2, ++ticket);
		page.tear_at = 3;
		page.stall = fault == 2;
		box.request.store (3, std::memory_order_release);
		await ([&] { return page.tearing.load () == 1; });
		if (fault == 1) old.reap (73);
		// No await, worker control, clock or reap inside this region.
		measuring = true;
		bool sent = submit (c, t, 3, ++ticket);
		bool wet = fallback.collect (c, ticket);
		measuring = false;
		CHECK (sent && !wet && !allocations && fallback.probes == budget);
		CHECK (!fallback.reply.output.audio && !fallback.reply.output.bank && !fallback.reply.extra);
		CHECK (fallback.panic.count == 48);
		for (unsigned ch = 0; ch < 2; ++ch)
			for (unsigned i = 0; i < t.size[3]; ++i) CHECK (fallback.plane (ch)[i] == 0.f);
		if (fault == 2) {
			CHECK (!kill (old.child, SIGKILL));
			old.reap (-SIGKILL);
		}
		CHECK (box.ack.load () == 2 && box.staging.parts[0].size == last.parts[0].size);
		CHECK (box.staging.parts[1].size * 2 == last.parts[1].size);
		CHECK (!box.confirm ({3, 3, t.pos[3]}, last));
	}
	CHECK (last.crc == crc && last.valid (at));
	if (!quantum && fault == 2) invalid_states (last);
	Host fresh (&last, at);
	CHECK (c.attach (fresh.page->audio));
	Grant stale;
	CHECK (c.reserve (ticket, {}, 32, stale) == Status::Stale);
	// The driver can regenerate history. Replayed output is checked but
	// never emitted downstream. No old wire ticket is reused.
	for (unsigned i = 2; i < blocks; ++i) ref.render (c, t, i, ++ticket);
	save (fresh.page->control, {4, ticket, t.pos[blocks]}, last);
	for (unsigned j = 0; j < 2; ++j) {
		CHECK (last.parts[j].size == ref.final.parts[j].size);
		CHECK (!std::memcmp (last.parts[j].bytes, ref.final.parts[j].bytes, last.parts[j].size));
	}
	unsigned live = fault ? 4 : 2;
	const char* modes[] = {"boundary", "torn", "stalled"};
	std::printf ("%u,%s,%llu,%u,%u,%u,%u,%u,%u,%016llx\n", quantum, modes[fault],
	             (unsigned long long)at.serial, t.pos[2], t.pos[live] - t.pos[2],
	             t.pos[blocks] - t.pos[live], fault ? t.size[3] : 0, fallback.probes, allocations,
	             (unsigned long long)ref.hash);
}

void rollback ()
{
	Mailbox box {};
	Echo a (0), b (1);
	Snapshot last {};
	Boundary first {1, 1, 32}, next {2, 2, 64};
	a.setActive (true);
	b.setActive (true);
	box.request.store (1);
	CHECK (box.save (first, a, b) && box.confirm (first, last));
	CHECK (last.parts[0].size == 24 && last.parts[1].size == 24);
	auto crc = last.crc;
	CHECK (!box.save (first, a, b));
	box.request.store (2);
	b.setActive (false); // second getState returns kResultFalse
	CHECK (!box.save (next, a, b) && box.ack.load () == 1);
	CHECK (box.staging.parts[0].size && !box.staging.parts[1].size && !box.confirm (next, last));
	CHECK (last.valid (first) && last.crc == crc);
	b.setActive (true);
	Boundary third {3, 3, 96};
	box.request.store (3);
	CHECK (box.save (third, a, b));
	box.staging.parts[0].bytes[1] ^= 1; // damage after ack, before confirmation
	CHECK (!box.confirm (third, last) && last.valid (first) && last.crc == crc);
	std::fprintf (stderr, "PASS failed getState, stale publication and damaged ack retain the prior pair\n");
}

void bounds ()
{
	Blob b {};
	unsigned char data[limit] {};
	Stream out (b, true);
	int32 count;
	int64 where;
	CHECK (out.write (data, limit, &count) == kResultOk && count == int32 (limit));
	CHECK (out.seek (-1, IBStream::kIBSeekEnd, &where) == kResultOk && where == limit - 1);
	CHECK (out.write (data, 2, &count) != kResultOk && !count && out.failed);
	Stream in (b, false);
	CHECK (in.seek (INT64_MAX, IBStream::kIBSeekEnd, nullptr) != kResultOk);
	Stream immutable (b, false);
	CHECK (immutable.write (data, 1, nullptr) != kResultOk);
	Stream invalid (b, false);
	CHECK (invalid.read (data, -1, &count) != kResultOk && !count);
}

} // namespace

int main ()
{
	bounds ();
	rollback ();
	check_callback_filter (dead_callback);
	std::puts ("quantum,fault,snapshot,checkpoint_frame,replay_frames,resumed_frames,silent_frames,probes,allocations,reference");
	for (unsigned n : {32u, 64u, 128u, 256u, 1024u, 0u}) {
		Timeline line (n);
		Reference ref;
		{
			Host uninterrupted;
			Client client (uninterrupted.page->audio, 2);
			for (unsigned i = 0; i < blocks; ++i) ref.render (client, line, i, i + 1, true);
			save (uninterrupted.page->control, {1, blocks, line.pos[blocks]}, ref.final);
		}
		for (unsigned fault = 0; fault < 3; ++fault) scenario (n, fault, line, ref);
	}
	int status;
	CHECK (waitpid (-1, &status, WNOHANG) == -1 && errno == ECHILD);
	std::fprintf (stderr, "PASS confirmed pair, worker death, torn save, stalled worker, bounded silence, exact replay and resumed PCM\n");
}
