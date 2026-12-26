// SPDX-License-Identifier: GPL-3.0-or-later
#include "vst_fixture.h"

namespace {
using namespace LabFixture;

Transport timeline (int64_t sample)
{
	return {sample, 48000, 120, sample / 24000., 7, 8, true, true};
}

void silence (Input in)
{
	for (unsigned c = 0; c < 2; ++c) std::fill_n (in.audio->audio[c], in.audio->frames, 0.f);
}

Output complete (Sender& s, uint64_t t)
{
	CHECK (s.commit (t) == Status::Ok);
	await ([&] { return s.ready (); });
	Output o;
	CHECK (s.finish (t, o) == Status::Ok);
	return o;
}

void verify_panic (Bank const& b)
{
	CHECK (b.count == 48 && b.valid (1, false));
	for (unsigned i = 0; i < b.count; ++i) {
		auto& ev = b.notes[i];
		CHECK (ev.kind == Kind::CC && ev.channel == i / 3 && !ev.value && !ev.offset);
		CHECK (ev.key == (i % 3 == 0 ? 64 : i % 3 == 1 ? 123 : 120));
	}
}

void panic (Sender& s)
{
	Bank b;
	CHECK (s.take_panic (b));
	verify_panic (b);
	CHECK (!s.take_panic (b) && !b.count);
}

void fallback (Sender& s)
{
	LabIPC::Block audio {};
	Bank controls {};
	std::fill_n (audio.audio[0], 1024, 1.f);
	std::fill_n (audio.audio[1], 1024, 1.f);
	audio.count = 64;
	CHECK (!s.silence_on_loss (0, audio, controls) && !s.silence_on_loss (1025, audio, controls));
	CHECK (s.silence_on_loss (32, audio, controls));
	CHECK (audio.frames == 32 && audio.channels == 2 && !audio.count);
	for (unsigned c = 0; c < 2; ++c) {
		for (unsigned i = 0; i < 32; ++i) CHECK (audio.audio[c][i] == 0.f);
		CHECK (audio.audio[c][32] == 1.f);
	}
	verify_panic (controls);
	CHECK (s.silence_on_loss (32, audio, controls) && !controls.count && !controls.used);
}

void accuracy ()
{
	Host h;
	Sender s (h.page->bus);
	Input in;
	Bank b;
	uint64_t t = 0;
	int64_t sample = -1024;
	for (unsigned n : {32u, 64u, 128u, 256u, 1024u}) {
		CHECK (s.reserve (++t, timeline (sample), n, in) == Status::Ok);
		for (unsigned c = 0; c < 2; ++c) std::fill_n (in.audio->audio[c], n, .5f);
		CHECK (in.midi (0, 0x90, 60, 127, 123));
		CHECK (in.midi (1, 0xb0, 1, 127));
		CHECK (in.midi (n / 2, 0x80, 60, 80, 122)); // wrong ID
		CHECK (in.midi (n / 2 + 1, 0x90, 60, 0, 123));
		CHECK (in.midi (n - 1, 0x9f, 127, 64, INT32_MAX));
		CHECK (in.midi (n - 1, 0x8f, 127, 0, INT32_MAX));
		CHECK (in.midi (n - 1, 0xbf, 127, 127));
		CHECK (in.midi (n - 1, 0xb0, 1, 0));
		CHECK (in.point (gain_id, 0, .5) && in.point (gain_id, n / 2, .125));
		CHECK (in.point (gain_id, n / 2, .25) && in.point (gain_id, n - 1, 1.));
		double precise = .123456789987654;
		CHECK (in.point (0x7fffffff, 0, precise));
		auto out = complete (s, t);
		CHECK (out.bank->count == 7 && out.bank->used == 4 && !s.take_panic (b));
		CHECK (out.bank->notes[1].kind == Kind::CC && out.bank->notes[1].offset == 1 &&
		       out.bank->notes[1].value == 1.f && out.bank->notes[1].key == 1);
		CHECK (out.bank->notes[2].id == 122 && out.bank->notes[2].value == 80 / 127.f);
		CHECK (out.bank->notes[3].kind == Kind::Off && out.bank->notes[6].channel == 15);
		CHECK (out.bank->notes[4].kind == Kind::CC && out.bank->notes[4].offset == n - 1 &&
		       !out.bank->notes[4].value);
		CHECK (out.bank->params[1].id == cc_base + 2047 && out.bank->params[2].count == 3);
		CHECK (out.bank->params[3].values[0] == precise);
		for (unsigned i = 0; i < n; ++i) {
			float x = i == n - 1 ? .5f : i < n / 2 ? .25f : .125f;
			if (i <= n / 2) x += 1.f;
			if (i && i < n - 1) x += .25f;
			CHECK (out.audio->audio[0][i] == x && out.audio->audio[1][i] == x);
		}
		auto& ctx = h.page->context;
		CHECK (ctx.projectTimeSamples == sample && ctx.sampleRate == 48000 && ctx.tempo == 120);
		CHECK (ctx.projectTimeMusic == timeline (sample).ppq && ctx.timeSigNumerator == 7 &&
		       ctx.timeSigDenominator == 8 && (ctx.state & ProcessContext::kRecording));
		CHECK (h.page->last_ppq == ctx.projectTimeMusic + (n - 1) / 24000.);
		sample += n;
	}
	// A tempo boundary splits two calls at an arbitrary frame.
	for (unsigned n : {1u, 13u, 19u}) {
		auto ctx = timeline (sample);
		ctx.tempo = n == 19 ? 90. : 120.;
		CHECK (s.reserve (++t, ctx, n, in) == Status::Ok);
		silence (in);
		CHECK (in.midi (n - 1, 0x90, 0, 127));
		auto out = complete (s, t);
		CHECK (out.audio->audio[1][n - 1] == 1.f);
		CHECK (h.page->last_ppq == ctx.ppq + (n - 1) * ctx.tempo / (60. * ctx.rate));
		sample += n;
	}
	auto stop = timeline (sample);
	stop.playing = stop.recording = false;
	CHECK (s.reserve (++t, stop, 32, in) == Status::Ok);
	panic (s);
	silence (in);
	CHECK (in.midi (17, 0x90, 0, 127));
	CHECK (complete (s, t).audio->audio[0][17] == 0 && h.page->last_ppq == stop.ppq);
	std::fprintf (stderr, "PASS VST3 notes/IDs, mapped CC, independent automation, sample offsets and transport\n");
}

void limits ()
{
	Host h;
	Sender s (h.page->bus);
	Input in;
	Output out;
	uint64_t t = 0;
	auto bad = [&] (Transport c, unsigned n) {
		CHECK (s.reserve (++t, c, n, in) == Status::Invalid && !in.audio);
	};
	bad (timeline (0), 0);
	bad (timeline (0), 1025);
	bad (timeline (INT64_MAX), 1);
	auto ctx = timeline (0);
	ctx.tempo = std::numeric_limits<double>::quiet_NaN ();
	bad (ctx, 64);
	ctx = timeline (0);
	ctx.denominator = 3;
	bad (ctx, 64);
	auto begin = [&] {
		CHECK (s.reserve (++t, timeline (0), 32, in) == Status::Ok);
		silence (in);
	};
	auto invalid = [&] {
		CHECK (s.commit (t) == Status::Invalid);
		CHECK (s.commit (t) == Status::Stale && s.finish (t, out) == Status::Stale && !out.audio);
		panic (s);
	};
	auto max = [&] {
		begin ();
		for (unsigned j = 0; j < events; ++j) CHECK (in.midi (j / 2, 0x90, j, 127));
		for (unsigned j = 0; j < queues; ++j) {
			for (unsigned k = 0; k < points; ++k) CHECK (in.point (j, k, k / 32.));
		}
		CHECK (in.point (7, 31, 1.));
	};
	max ();
	auto o = complete (s, t);
	CHECK (o.bank->count == events && o.bank->used == queues);
	CHECK (o.bank->params[7].count == points && o.bank->params[7].values[31] == 1.);
	max ();
	CHECK (!in.midi (31, 0x80, 63, 0));
	invalid ();
	max ();
	CHECK (!in.point (8, 0, 0.));
	invalid ();
	CHECK (s.reserve (++t, timeline (0), 64, in) == Status::Ok);
	for (unsigned k = 0; k < points; ++k) CHECK (in.point (0, k, 0.));
	CHECK (!in.point (0, 32, 1.));
	invalid ();
	for (int offset : {-1, 32, 65536}) {
		begin (); CHECK (!in.midi (offset, 0x90, 0, 0)); invalid ();
		begin (); CHECK (!in.point (0, offset, .5)); invalid ();
	}
	for (double v : {-.01, 1.01, std::numeric_limits<double>::infinity (), std::numeric_limits<double>::quiet_NaN ()}) {
		begin (); CHECK (!in.point (0, 0, v)); invalid ();
	}
	begin (); CHECK (!in.point (kNoParamId, 0, 1)); invalid ();
	begin (); CHECK (in.midi (0, 0xb0, 1, 127) && !in.point (cc_base + 1, 0, .5)); invalid ();
	begin (); CHECK (!in.point (cc_base + 2047, 0, .5)); invalid ();
	begin (); CHECK (in.point (1, 2, .5) && !in.point (1, 1, .5)); invalid ();
	begin (); CHECK (in.midi (1, 0x80, 0, 0) && !in.midi (0, 0x90, 0, 1)); invalid ();
	begin (); CHECK (!in.midi (0, 0x90, 128, 1)); invalid ();
	begin (); CHECK (!in.midi (0, 0xb0, 0, 128)); invalid ();
	begin (); CHECK (!in.midi (0, 0x90, 1, 1, -2)); invalid ();
	begin (); CHECK (!in.midi (0, 0xf0, 1, 1)); invalid ();
	begin (); in.bank->count = events + 1; invalid ();
	begin (); in.bank->used = queues + 1; invalid ();
	begin (); in.audio->frames = 33; invalid ();
	// A mapped CC adds an output event to an already full echo list.
	// No partial MIDI, feedback or processed audio may escape this block.
	begin ();
	CHECK (in.midi (0, 0xb0, 1, 127));
	for (unsigned j = 0; j < events; ++j) CHECK (in.midi (j / 2, 0x90, j, 127));
	CHECK (s.commit (t) == Status::Ok);
	await ([&] { return s.ready (); });
	CHECK (s.finish (t, out) == Status::Rejected && !out.audio && !out.bank);
	panic (s);
	begin (); CHECK (complete (s, t).audio->audio[0][0] == 0.f);
	// Inject mismatched reply metadata only after the worker releases it.
	begin (); CHECK (s.commit (t) == Status::Ok);
	await ([&] { return s.ready (); });
	h.page->bus.packets[(h.page->bus.ring.done.load () - 1) % LabIPC::capacity].ticket = t - 1;
	CHECK (s.finish (t, out) == Status::Rejected && !out.audio && !out.bank);
	panic (s);
	begin (); CHECK (s.commit (t) == Status::Ok);
	await ([&] { return s.ready (); });
	s.seek ();
	CHECK (s.finish (t, out) == Status::Stale && !out.audio && !out.bank);
	panic (s);
	std::fprintf (stderr, "PASS exact limits, poisoned overflow, malformed MIDI/offsets/transport and recovery\n");
}

void faults ()
{
	Host h;
	Sender s (h.page->bus);
	Input in, duplicate;
	Output o;
	auto open = [&] (uint64_t t) {
		CHECK (s.reserve (t, timeline (int64_t (t - 1) * 32), 32, in) == Status::Ok);
		silence (in);
	};
	CHECK (s.reserve (0, timeline (0), 32, in) == Status::Stale);
	open (1);
	CHECK (in.midi (0, 0x90, 60, 127));
	CHECK (s.reserve (2, timeline (32), 32, duplicate) == Status::Busy);
	CHECK (complete (s, 1).audio->audio[0][0] == 1.f);
	open (2);
	CHECK (complete (s, 2).audio->audio[0][0] == 1.f); // held across blocks

	// Do not return events from an expired slot, even if DSP ran before timeout.
	h.page->hold.store (1);
	open (3);
	CHECK (in.midi (31, 0x80, 60, 0) && in.point (gain_id, 0, .125));
	CHECK (s.commit (3) == Status::Ok);
	await ([&] { return h.page->entered.load (); });
	CHECK (s.finish (3, o) == Status::Late && !o.audio && !o.bank);
	fallback (s);
	CHECK (s.reserve (3, timeline (64), 32, duplicate) == Status::Stale);
	for (unsigned t = 4; t < 3 + LabIPC::capacity; ++t) {
		open (t);
		CHECK (in.midi (0, 0x90, 42, 127) && s.commit (t) == Status::Ok);
		CHECK (s.finish (t, o) == Status::Late);
	}
	CHECK (s.reserve (11, timeline (320), 32, in) == Status::Full && !in.bank);
	h.page->hold.store (0);
	await ([&] { return h.page->bus.ring.done.load () == h.page->bus.ring.sent.load (); });
	CHECK (h.page->calls == 3); // unstarted stale events never executed
	panic (s);
	open (12);
	in.audio->audio[0][0] = 1.f;
	CHECK (s.commit (3) == Status::Stale && s.finish (3, o) == Status::Stale);
	o = complete (s, 12);
	CHECK (!o.bank->count && !o.bank->used && o.audio->audio[0][0] == 1.f && o.audio->audio[0][1] == 0.f);
	CHECK (s.finish (12, o) == Status::Stale && !o.bank);

	// Drop a note-off entirely. A ticket gap and a seek both fence old voices.
	open (13); CHECK (in.midi (0, 0x90, 60, 127)); complete (s, 13);
	open (15); panic (s); CHECK (!complete (s, 15).audio->audio[0][0]);
	open (16); CHECK (in.midi (0, 0x90, 60, 127)); complete (s, 16);
	CHECK (s.reserve (17, timeline (-512), 32, in) == Status::Ok);
	panic (s); silence (in); CHECK (!complete (s, 17).audio->audio[0][0]);
	open (18); s.seek (); CHECK (s.commit (18) == Status::Stale); panic (s);
	h.page->reject.store (1);
	open (19); CHECK (s.commit (19) == Status::Ok);
	await ([&] { return s.ready (); });
	CHECK (s.finish (19, o) == Status::Rejected && !o.audio);
	panic (s); h.page->reject.store (0);
	open (20); CHECK (in.midi (0, 0x90, 60, 127)); complete (s, 20);

	// Disconnect during note-off. The watermark belongs to the sender,
	// not to the mapping, so retries on a brand new worker remain stale.
	h.page->entered.store (0);
	h.page->hold.store (1);
	open (21); CHECK (in.midi (0, 0x80, 60, 0) && s.commit (21) == Status::Ok);
	await ([&] { return h.page->entered.load (); });
	h.stop (true);
	s.disconnect ();
	fallback (s);
	CHECK (s.finish (21, o) == Status::Stale && !o.bank);
	CHECK (s.reserve (22, timeline (0), 32, in) == Status::Disconnected);
	CHECK (!s.attach (h.page->bus));
	Host replacement;
	CHECK (s.attach (replacement.page->bus));
	panic (s);
	for (unsigned t : {1u, 21u, 22u}) CHECK (s.reserve (t, timeline (0), 32, in) == Status::Stale);
	open (23); o = complete (s, 23);
	CHECK (o.audio->audio[0][0] == 0.f && !o.bank->count && replacement.page->calls == 1);
	std::fprintf (stderr, "PASS late completion, full, gap, seek, lost note-off, panic, disconnect and retry fence\n");
}

// Compare identical producers and processors. Count only explicit bulk
// transfers between staging and the shared slot, in both directions.
struct Copies {
	unsigned calls = 0, bytes = 0;
	void copy (void* dst, void const* src, unsigned n)
	{
		if (!n) return;
		std::memcpy (dst, src, n);
		++calls;
		bytes += n;
	}
	void move (Input to, Output from)
	{
		unsigned n = from.audio->frames;
		to.audio->channels = 2;
		to.audio->frames = n;
		to.audio->count = 0;
		for (unsigned c = 0; c < 2; ++c) copy (to.audio->audio[c], from.audio->audio[c], n * sizeof (float));
		auto& dst = *to.bank;
		auto& src = *from.bank;
		dst.clear ();
		dst.used = src.used;
		dst.count = src.count;
		copy (dst.notes, src.notes, sizeof (Note) * src.count);
		for (unsigned j = 0; j < src.used; ++j) {
			auto& q = src.params[j];
			auto& d = dst.params[j];
			d.id = q.id;
			d.count = q.count;
			copy (d.offsets, q.offsets, q.count * sizeof (uint16_t));
			copy (d.values, q.values, q.count * sizeof (double));
		}
	}
};

float source (unsigned t, unsigned c, unsigned i)
{
	return float (1 + (t + i * 5 + c * 71) % 127) / 256.f;
}

void profile (unsigned n, unsigned count, unsigned parameters, unsigned blocks, bool staged)
{
	Host h;
	Sender s (h.page->bus);
	LabIPC::Block local {};
	Bank scratch {};
	std::vector<uint64_t> client (blocks), total (blocks);
	unsigned expected_bytes = 2 * (2 * n * sizeof (float) + count * sizeof (Note) +
	                               parameters * points * (sizeof (double) + sizeof (uint16_t)));
	Copies copies;
	for (unsigned t = 0; t < blocks + 8; ++t) {
		Input direct;
		copies = {};
		auto start = Clock::now ();
		CHECK (s.reserve (t + 1, timeline (int64_t (t) * n), n, direct) == Status::Ok);
		Input in = direct;
		if (staged) {
			scratch.clear ();
			local.frames = n;
			in = {&local, &scratch};
		}
		for (unsigned c = 0; c < 2; ++c) {
			for (unsigned i = 0; i < n; ++i) in.audio->audio[c][i] = source (t, c, i);
		}
		for (unsigned j = 0; j < count; ++j) {
			CHECK (in.midi (j * n / count, j % 2 ? 0x80 : 0x90, 60, 127, 5));
		}
		for (unsigned j = 0; j < parameters; ++j) {
			for (unsigned i = 0; i < points; ++i) CHECK (in.point (100 + j, i, (i + j) / 64.));
		}
		if (staged) copies.move (direct, {in.audio, in.bank});
		CHECK (s.commit (t + 1) == Status::Ok);
		auto sent = Clock::now ();
		await ([&] { return s.ready (); });
		auto received = Clock::now ();
		Output o;
		CHECK (s.finish (t + 1, o) == Status::Ok);
		if (staged) {
			copies.move ({&local, &scratch}, o);
			o = {&local, &scratch};
		}
		auto end = Clock::now ();
		if (t >= 8) {
			client[t - 8] = std::chrono::duration_cast<std::chrono::nanoseconds> ((sent - start) + (end - received)).count ();
			total[t - 8] = std::chrono::duration_cast<std::chrono::nanoseconds> (end - start).count ();
		}
		CHECK (copies.bytes == (staged ? expected_bytes : 0));
		CHECK (copies.calls == (staged ? 2 * (2 + unsigned (count > 0) + parameters * 2) : 0));
		CHECK (o.bank->count == count && o.bank->used == parameters);
		for (unsigned j = 0; j < parameters; ++j) {
			auto& q = o.bank->params[j];
			CHECK (q.id == 100 + j && q.count == points);
			for (unsigned i = 0; i < points; ++i) CHECK (q.offsets[i] == i && q.values[i] == (i + j) / 64.);
		}
		unsigned note = 0;
		for (unsigned i = 0; i < n; ++i) {
			while (note < count && note * n / count == i) {
				auto& a = o.bank->notes[note];
				CHECK (a.offset == i && a.key == 60 && a.id == 5 && a.kind == (note % 2 ? Kind::Off : Kind::On));
				++note;
			}
			for (unsigned c = 0; c < 2; ++c) {
				float ref = source (t, c, i) + (note & 1);
				CHECK (!std::memcmp (&ref, &o.audio->audio[c][i], sizeof ref));
			}
		}
	}
	std::sort (client.begin (), client.end ());
	std::sort (total.begin (), total.end ());
	auto mid = (blocks - 1) / 2;
	std::printf ("%s,%u,%u,%u,%u,%u,%u,%zu,%llu,%llu\n", staged ? "staged" : "direct", n, count,
	             parameters * points, blocks, copies.calls, copies.bytes, sizeof (Bus),
	             (unsigned long long)client[mid], (unsigned long long)total[mid]);
}
} // namespace

int main (int argc, char** argv)
{
	CHECK (argc == 2);
	char* end;
	unsigned long blocks = std::strtoul (argv[1], &end, 10);
	bool tests_only = !std::strcmp (argv[1], "--functional-only");
	CHECK (tests_only || (!*end && blocks && blocks <= 1000000));
	accuracy ();
	limits ();
	faults ();
	if (tests_only) return 0;
	std::puts ("path,frames,notes,points,blocks,bulk_copies,bulk_bytes,bus_bytes,client_p50_ns,roundtrip_p50_ns");
	for (unsigned n : {32u, 64u, 128u, 256u, 1024u}) {
		for (bool staged : {false, true}) {
			profile (n, 0, 0, blocks, staged);
			profile (n, 8, 1, blocks, staged);
			profile (n, events, queues, blocks, staged);
		}
	}
	int status;
	CHECK (waitpid (-1, &status, WNOHANG) == -1 && errno == ECHILD);
	std::fprintf (stderr, "PASS exact round trips and bulk copy accounting, bus=%zu sender=%zu bytes\n", sizeof (Bus), sizeof (Sender));
}
