// SPDX-License-Identifier: GPL-3.0-or-later
#include "vst_pins.h"

#include <algorithm>
#include <cerrno>
#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <new>
#include <sched.h>
#include <sys/mman.h>
#include <sys/prctl.h>
#include <sys/wait.h>
#include <unistd.h>

// Linker audit of explicit parent-side bulk copies touching mapped PCM.
static const LabIPC::Block* watched;
static const LabPins::Extra* planes;
static volatile unsigned copied;

static bool touches (void const* ptr, size_t bytes)
{
	auto address = reinterpret_cast<uintptr_t> (ptr);
	auto overlaps = [&] (void const* p, size_t n) {
		auto base = reinterpret_cast<uintptr_t> (p);
		return address < base + n && address + bytes > base;
	};
	return watched && (overlaps (watched->audio, sizeof watched->audio) ||
	                   overlaps (planes->key, sizeof planes->key) || overlaps (planes->tap, sizeof planes->tap));
}

#define WATCH(symbol) \
	extern "C" void* __real_##symbol (void*, const void*, size_t); \
	extern "C" void* __wrap_##symbol (void* dst, const void* src, size_t n) { \
		if (touches (dst, n) || touches (src, n)) copied += n; \
		return __real_##symbol (dst, src, n); \
	}
WATCH (memcpy)
WATCH (memmove)
#undef WATCH

namespace {
using namespace LabPins;
#define CHECK(x) do { if (!(x)) { std::fprintf (stderr, "FAIL line %d: %s\n", __LINE__, #x); std::exit (1); } } while (0)

constexpr unsigned total = 3077;
constexpr unsigned marks[] = {0, 1, 16, 31, 32, 63, 64, 127, 128, 255, 256, 511, 512, 1023, 1024,
                              1025, 1535, 2047, 2048, 2050, 3075, 3076};
constexpr unsigned mark_count = sizeof marks / sizeof marks[0];
// Separate automation and CC clocks, including both coincident and lone events.
constexpr unsigned at[3][mark_count] = {
	{0, 3, 5, 6, 12, 19, 28, 33, 54, 64, 82, 99, 142, 270, 348, 610, 999, 1024, 1539, 2047, 3002, 3076},
	{0, 7, 9, 12, 17, 29, 56, 76, 80, 83, 91, 126, 128, 222, 391, 745, 985, 1023, 1314, 2099, 2947, 3075},
	{0, 4, 10, 15, 23, 45, 54, 78, 82, 96, 123, 257, 347, 447, 534, 641, 756, 805, 1025, 1559, 2113, 3074}
};
constexpr float guard = -1001.f;
constexpr ParamID ids[] = {gain_id, gain_id + 1, cc_base + 1};
constexpr const char* modes[] = {"off", "left", "mono", "swap"};

struct Page {
	Shared ipc;
	alignas (64) std::atomic<uint64_t> stop {0}, crash {0};
	unsigned calls[2] {};
};

// Two host-owned native IAudioProcessor fixtures. The preprocessor uses
// the sidechain under MIDI control. The postprocessor uses the other pin
// under CC control and exposes the received key signal on a second bus.
template<bool post>
class Effect final : public Adapter::Borrowed<IAudioProcessor> {
	Page& page;
	unsigned width;
	uint64_t silent;
	bool active = false;
	float gain = 1, gate = 0, cc = 0;
	int32 held = -1;
	SpeakerArrangement arrangement;

public:
	Effect (Page& p, Route const& r)
		: Borrowed (IAudioProcessor_iid), page (p), width (r.channels),
		  silent ((r.key[0] < 0 ? 1u : 0u) | (r.key[1] < 0 ? 2u : 0u)), arrangement (r.arrangement ()) {}

	tresult PLUGIN_API setBusArrangements (SpeakerArrangement* a, int32 na, SpeakerArrangement* b, int32 nb) override
	{
		return na == 2 && nb == (post ? 2 : 1) && a[0] == arrangement && b[0] == arrangement &&
		       a[1] == SpeakerArr::kStereo && (!post || b[1] == SpeakerArr::kStereo) ? kResultOk : kResultFalse;
	}
	tresult PLUGIN_API getBusArrangement (BusDirection dir, int32 i, SpeakerArrangement& value) override
	{
		if (i < 0 || i > 1 || (dir == kOutput && !post && i)) return kInvalidArgument;
		value = i ? SpeakerArr::kStereo : arrangement;
		return kResultOk;
	}
	tresult PLUGIN_API canProcessSampleSize (int32 s) override { return s == kSample32 ? kResultOk : kResultFalse; }
	uint32 PLUGIN_API getLatencySamples () override { return 0; }
	uint32 PLUGIN_API getTailSamples () override { return 0; }
	tresult PLUGIN_API setupProcessing (ProcessSetup& s) override
	{
		return s.sampleRate == 48000 && s.maxSamplesPerBlock == max_frames && s.symbolicSampleSize == kSample32
		       ? kResultOk : kResultFalse;
	}
	tresult PLUGIN_API setProcessing (TBool enabled) override
	{
		active = enabled;
		gain = 1;
		gate = cc = 0;
		held = -1;
		return kResultOk;
	}
	tresult PLUGIN_API process (ProcessData& d) override
	{
		if (!active || d.numInputs != 2 || d.numOutputs != (post ? 2 : 1) ||
		    d.inputs[1].numChannels != 2 || d.inputs[1].silenceFlags != silent ||
		    (post && d.outputs[1].numChannels != 2) || d.inputs[0].numChannels != int32 (width) ||
		    d.outputs[0].numChannels != int32 (width) || d.symbolicSampleSize != kSample32) return kResultFalse;
		auto& notes = *d.inputEvents;
		auto& changes = *d.inputParameterChanges;
		auto& ctx = *d.processContext;
		if (ctx.sampleRate != 48000 || ctx.tempo != 120 || !(ctx.state & ProcessContext::kPlaying) ||
		    ctx.projectTimeMusic != ctx.projectTimeSamples / 24000.) return kResultFalse;
		int32 next = 0, point[queues] {};
		IParamValueQueue* params[queues] {};
		IParamValueQueue* feedback[queues] {};
		for (int32 j = 0; j < changes.getParameterCount (); ++j) {
			params[j] = changes.getParameterData (j);
			int32 slot;
			feedback[j] = d.outputParameterChanges->addParameterData (params[j]->getParameterId (), slot);
			if (!feedback[j]) return kResultFalse;
		}
		Event e {};
		if (notes.getEventCount () && notes.getEvent (0, e) != kResultOk) return kResultFalse;
		auto key = d.inputs[1].channelBuffers32;
		for (int32 i = 0; i < d.numSamples; ++i) {
			for (int32 j = 0; j < changes.getParameterCount (); ++j) {
				auto& q = *params[j];
				if (point[j] == q.getPointCount ()) continue;
				int32 at;
				double value;
				if (q.getPoint (point[j], at, value) != kResultOk) return kResultFalse;
				if (at != i) continue;
				if (q.getParameterId () == gain_id + unsigned (post)) gain = float (value);
				if (q.getParameterId () == cc_base + 1) cc = float (value);
				int32 index;
				if (feedback[j]->addPoint (i, value, index) != kResultOk || index != point[j]++) return kResultFalse;
			}
			while (next < notes.getEventCount () && e.sampleOffset == i) {
				if (e.ppqPosition != (ctx.projectTimeSamples + i) / 24000.) return kResultFalse;
				if (e.type == Event::kNoteOnEvent) {
					held = e.noteOn.noteId;
					gate = e.noteOn.velocity;
				} else if (e.type == Event::kNoteOffEvent && e.noteOff.noteId == held) {
					held = -1;
					gate = 0;
				} else return kResultFalse;
				if (d.outputEvents->addEvent (e) != kResultOk) return kResultFalse;
				if (++next < notes.getEventCount () && notes.getEvent (next, e) != kResultOk) return kResultFalse;
			}
			for (unsigned c = 0; c < width; ++c) {
				float x = d.inputs[0].channelBuffers32[c][i] * gain;
				d.outputs[0].channelBuffers32[c][i] = post ? x + key[1 - c % 2][i] * cc + gate / 16.f
				                                             : x - key[c % 2][i] * gate;
			}
			if (post) {
				for (unsigned c = 0; c < 2; ++c) d.outputs[1].channelBuffers32[c][i] = key[c][i];
				if (i == d.numSamples / 2 && page.crash.load (std::memory_order_relaxed)) _exit (73);
			}
		}
		if (post) d.outputs[1].silenceFlags = d.inputs[1].silenceFlags;
		++page.calls[post];
		return kResultOk;
	}
};

struct Host {
	Page* page;
	pid_t child;

	explicit Host (Route r)
	{
		CHECK (r.valid ());
		void* p = mmap (nullptr, sizeof (Page), PROT_READ | PROT_WRITE, MAP_SHARED | MAP_ANONYMOUS, -1, 0);
		CHECK (p != MAP_FAILED);
		std::memset (p, 0, sizeof (Page));
		page = new (p) Page {};
		auto parent = getpid ();
		child = fork ();
		CHECK (child >= 0);
		if (!child) {
			if (prctl (PR_SET_PDEATHSIG, SIGKILL) || getppid () != parent) _exit (1);
			Effect<false> pre (*page, r);
			Effect<true> post (*page, r);
			Chain chain (page->ipc, r, pre, post);
			if (!chain.activate ()) _exit (2);
			unsigned idle = 0;
			while (!page->stop.load (std::memory_order_relaxed)) {
				if (chain.step ()) idle = 0;
				else if (++idle == 4096) { idle = 0; sched_yield (); }
			}
			pre.setProcessing (false);
			post.setProcessing (false);
			_exit (0);
		}
		CHECK (!madvise (p, sizeof (Page), MADV_DONTFORK));
	}
	void reap (int expected)
	{
		int status;
		CHECK (child > 0 && waitpid (child, &status, 0) == child);
		CHECK (WIFEXITED (status) && WEXITSTATUS (status) == expected);
		child = -1;
	}
	~Host ()
	{
		if (child > 0) {
			page->stop.store (1);
			reap (0);
		}
		page->~Page ();
		CHECK (!munmap (page, sizeof (Page)));
	}
};

void wait_ready (Client& c)
{
	auto limit = std::chrono::steady_clock::now () + std::chrono::seconds (2);
	for (unsigned spin = 0; !c.ready (); ++spin) {
		if ((spin & 4095) == 4095) {
			CHECK (std::chrono::steady_clock::now () < limit);
			sched_yield ();
		}
	}
}

Route route (unsigned n, unsigned mode)
{
	Route r {};
	r.channels = n;
	for (unsigned i = 0; i < n; ++i) {
		r.input[i] = (i + 1) % n;
		r.output[i] = n == 6 ? n - 1 - i : i;
	}
	r.key[0] = mode == 0 ? -1 : mode == 3 ? 1 : 0;
	r.key[1] = mode < 2 ? -1 : 0;
	r.tap[0] = 1;
	r.tap[1] = 0;
	return r;
}

Transport timeline (unsigned pos)
{
	int64_t sample = int64_t (pos) - 257;
	return {sample, 48000, 120, sample / 24000., 7, 8, true, false};
}

float main_sample (unsigned pos, unsigned pin)
{
	return float (int ((pos * 23 + pin * 61) % 509) - 254) / 256.f;
}

float key_sample (unsigned pos, unsigned pin)
{
	return float (1 + (pos * 7 + pin * 29) % 127) / (pin ? -128.f : 128.f);
}

double value (unsigned j, unsigned k)
{
	if (j == 2) return ((k * 19 + 7) % 128) / 127.;
	return (1 + (k * 7 + j * 11) % 29) / 31.;
}

Event marker (unsigned k, unsigned start)
{
	Event e {};
	e.sampleOffset = marks[k] - start;
	e.flags = Event::kIsLive | Event::kUserReserved1;
	e.ppqPosition = timeline (marks[k]).ppq;
	auto pair = k / 2;
	auto key = int16 (60 + pair);
	int32 id = 1000 + pair;
	if (!(k % 2)) {
		e.type = Event::kNoteOnEvent;
		e.noteOn = {15, key, .125f * (1 + pair), (pair + 1) / 13.f, int32 (marks[k + 1] - marks[k]), id};
	} else {
		e.type = Event::kNoteOffEvent;
		e.noteOff = {15, key, .375f, id, -.25f};
	}
	return e;
}

void fill (Grant& g, unsigned start)
{
	auto& b = *g.input.audio;
	CHECK (&b == watched && g.extra == planes);
	for (unsigned c = 0; c < b.channels; ++c) {
		for (unsigned i = 0; i < b.frames; ++i) b.audio[c][i] = main_sample (start + i, c);
	}
	for (unsigned c = 0; c < 2; ++c) {
		for (unsigned i = 0; i < b.frames; ++i) g.extra->key[c][i] = key_sample (start + i, c);
	}
	if (b.frames < max_frames) {
		for (unsigned c = 0; c < b.channels; ++c) b.audio[c][b.frames] = guard;
		for (auto& plane : g.extra->tap) plane[b.frames] = guard;
	}
	auto t = timeline (start);
	Adapter::Events basic (*g.input.bank, b.frames, t, true);
	Notes events_in (basic, g.extra->source, true);
	Adapter::Changes params (*g.input.bank, b.frames, true);
	for (unsigned k = 0; k < mark_count; ++k) {
		if (marks[k] < start || marks[k] >= start + b.frames) continue;
		auto e = marker (k, start);
		CHECK (events_in.addEvent (e) == kResultOk);
	}
	for (unsigned j = 0; j < 3; ++j) {
		for (unsigned k = 0; k < mark_count; ++k) {
			if (at[j][k] < start || at[j][k] >= start + b.frames) continue;
			unsigned offset = at[j][k] - start;
			if (j == 2) {
				CHECK (g.input.midi (offset, 0xb0, 1, (k * 19 + 7) % 128));
				continue;
			}
			int32 slot, index;
			auto* q = params.addParameterData (ids[j], slot);
			CHECK (q && q->addPoint (offset, value (j, k), index) == kResultOk);
		}
	}
}

// A streaming sink. No output block is copied back into private storage.
// Golden samples are evaluated directly at absolute positions.
struct Sink {
	unsigned frames = 0, notes = 0, seen[3] {};
	uint64_t digest = 0;
	void sample (float actual, float reference)
	{
		CHECK (!std::memcmp (&actual, &reference, sizeof actual));
		uint32_t bits;
		std::memcpy (&bits, &actual, sizeof bits);
		digest = (digest * 1099511628211ULL) ^ bits;
	}

	void consume (Reply const& result, unsigned n, unsigned channels, unsigned mode)
	{
		auto& audio = *result.output.audio;
		auto& bank = *result.output.bank;
		auto& x = *result.extra;
		CHECK (&audio == watched && &x == planes && audio.frames == n && audio.channels == channels);
		CHECK (x.silence == (mode == 0 ? 3u : mode == 1 ? 1u : 0u));
		if (n < max_frames) {
			for (unsigned c = 0; c < channels; ++c) CHECK (audio.audio[c][n] == guard);
			for (auto& plane : x.tap) CHECK (plane[n] == guard);
		}
		unsigned local = 0, used = 0;
		for (unsigned j = 0; j < 3; ++j) {
			unsigned first = seen[j], end = first;
			while (end < mark_count && at[j][end] < frames + n) ++end;
			if (first == end) continue;
			CHECK (used < bank.used);
			auto& q = bank.params[used++];
			CHECK (q.id == ids[j] && q.count == end - first);
			for (unsigned k = first; k < end; ++k) {
				CHECK (q.offsets[k - first] + frames == at[j][k] && q.values[k - first] == value (j, k));
			}
		}
		CHECK (used == bank.used);
		for (unsigned i = 0; i < n; ++i, ++frames) {
			if (notes < mark_count && marks[notes] == frames) {
				auto e = marker (notes, frames - i);
				CHECK (local < bank.count);
				auto& a = bank.notes[local];
				auto& d = x.result.record[local];
				CHECK (a.offset == i && a.channel == 15 && a.key == 60 + notes / 2 && a.id == int32 (1000 + notes / 2));
				CHECK (x.result.present & (uint64_t (1) << local));
				CHECK (d.flags == e.flags && d.ppq == e.ppqPosition);
				if (notes & 1) {
					CHECK (a.kind == Kind::Off && a.value == e.noteOff.velocity && d.tuning == e.noteOff.tuning);
				} else {
					CHECK (a.kind == Kind::On && a.value == e.noteOn.velocity && d.tuning == e.noteOn.tuning &&
					       d.length == e.noteOn.length);
				}
				++notes;
				++local;
			}
			unsigned k = notes - 1; // first marker is at sample zero
			float gate = k % 2 ? 0.f : (k / 2 + 1) / 13.f;
			for (unsigned j = 0; j < 3; ++j) {
				if (seen[j] < mark_count && at[j][seen[j]] == frames) ++seen[j];
			}
			float a = float (value (0, seen[0] - 1)), b = float (value (1, seen[1] - 1));
			float cc = float (value (2, seen[2] - 1));
			float l = key_sample (frames, 0), r = key_sample (frames, 1);
			CHECK (x.key[0][i] == l && x.key[1][i] == r); // sidechain inputs unchanged
			float key[] = {mode == 0 ? 0.f : mode == 3 ? r : l, mode < 2 ? 0.f : l};
			for (unsigned pin = 0; pin < channels; ++pin) {
				auto c = channels == 6 ? 5 - pin : pin;
				auto source = c + 1 == channels ? 0 : c + 1;
				float intermediate = main_sample (frames, source) * a - key[c % 2] * gate;
				sample (audio.audio[pin][i], intermediate * b + key[1 - c % 2] * cc + gate / 16.f);
			}
			sample (x.tap[0][i], key[1]);
			sample (x.tap[1][i], key[0]);
		}
		CHECK (bank.count == local);
	}
};

void begin_watch (Shared& bus)
{
	auto slot = bus.main.ring.sent.load () % capacity;
	planes = &bus.slots[slot];
	watched = &bus.main.ring.slots[slot].block;
}

void end_watch ()
{
	watched = nullptr;
	planes = nullptr;
}

void matrix (unsigned channels, unsigned mode)
{
	Host h (route (channels, mode));
	Client c (h.page->ipc, channels);
	uint64_t ticket = 0, reference = 0;
	for (unsigned quantum : {32u, 64u, 128u, 256u, 1024u, 0u}) {
		Sink sink;
		unsigned blocks = 0;
		// Moving back to sample 0 automatically fences the preceding run.
		while (sink.frames < total) {
			constexpr unsigned pattern[] = {1, 17, 31, 127, 255, 513, 1024, 7};
			unsigned n = std::min (total - sink.frames, quantum ? quantum : pattern[blocks % 8]);
			Grant g;
			begin_watch (h.page->ipc);
			CHECK (c.reserve (++ticket, timeline (sink.frames), n, g) == Status::Ok);
			fill (g, sink.frames);
			CHECK (c.commit (ticket) == Status::Ok);
			wait_ready (c);
			Reply result;
			CHECK (c.finish (ticket, result) == Status::Ok);
			sink.consume (result, n, channels, mode);
			end_watch ();
			++blocks;
		}
		CHECK (!copied && sink.frames == total && sink.notes == mark_count);
		for (unsigned count : sink.seen) CHECK (count == mark_count);
		CHECK (h.page->calls[0] == ticket && h.page->calls[1] == ticket);
		if (quantum == 32) reference = sink.digest;
		CHECK (sink.digest == reference);
		std::printf ("%u,%s,%u,%u,%u,%u,%u,%016llx,%u,%zu\n", channels, modes[mode], quantum, blocks,
		             sink.frames, sink.notes, 3 * sink.notes, (unsigned long long)sink.digest, copied, sizeof (Shared));
	}
}

void faults ()
{
	auto r = route (6, 3);
	Host old (r);
	Client c (old.page->ipc, 6);
	Grant g;
	Reply out;
	begin_watch (old.page->ipc);
	float calibration[8] {};
	std::memcpy (calibration, planes->key[0], sizeof calibration);
	std::memmove (calibration, watched->audio[0], sizeof calibration);
	CHECK (copied == 2 * sizeof calibration);
	copied = 0;
	CHECK (c.reserve (1, timeline (0), 129, g) == Status::Ok);
	fill (g, 0);
	old.page->crash.store (1);
	CHECK (c.commit (1) == Status::Ok);
	old.reap (73);
	CHECK (old.page->calls[0] == 1 && !old.page->calls[1]);
	CHECK (c.finish (1, out) == Status::Late && !out.output.audio && !out.output.bank && !out.extra);
	end_watch ();
	c.disconnect ();
	Bank panic;
	CHECK (c.panic (panic) && panic.count == 48);
	Host fresh (r);
	CHECK (c.attach (fresh.page->ipc));
	CHECK (c.reserve (1, timeline (0), 129, g) == Status::Stale && !g.input.audio && !g.extra);
	CHECK (c.reserve (2, timeline (129), 65, g) == Status::Ok);
	for (unsigned j = 0; j < 6; ++j) std::fill_n (g.input.audio->audio[j], 65, .25f);
	for (auto& key : g.extra->key) std::fill_n (key, 65, 0.f);
	CHECK (c.commit (2) == Status::Ok);
	wait_ready (c);
	CHECK (c.finish (2, out) == Status::Ok && !out.output.bank->count && !out.output.bank->used);
	for (unsigned j = 0; j < 6; ++j)
		for (unsigned i = 0; i < 65; ++i) CHECK (out.output.audio->audio[j][i] == .25f);

	// Damage only the side-bus identity after publication. No mismatched
	// pair may be returned even if the primary audio slot is otherwise valid.
	begin_watch (fresh.page->ipc);
	CHECK (c.reserve (3, timeline (0), 256, g) == Status::Ok);
	fill (g, 0);
	CHECK (c.commit (3) == Status::Ok);
	wait_ready (c);
	fresh.page->ipc.slots[1].ticket = 2;
	CHECK (c.finish (3, out) == Status::Rejected && !out.output.audio && !out.output.bank && !out.extra);
	end_watch ();
	begin_watch (fresh.page->ipc);
	CHECK (c.reserve (4, timeline (0), 1024, g) == Status::Ok);
	fill (g, 0);
	CHECK (c.commit (4) == Status::Ok);
	wait_ready (c);
	CHECK (c.finish (4, out) == Status::Ok);
	Sink sink;
	sink.consume (out, 1024, 6, 3);
	end_watch ();
	CHECK (!copied);
	std::fprintf (stderr, "PASS copy counter calibration, worker loss during second processor, restart, stale and mismatched sidechain\n");
}

// Fill the whole event list, then reuse the same slot with raw MIDI.
// Its flags, tuning and duration must not leak from the previous lap.
void reuse ()
{
	Host host (route (2, 0));
	Client client (host.page->ipc, 2);
	constexpr unsigned n = LabVst::events;
	for (unsigned t = 1; t <= capacity + 1; ++t) {
		begin_watch (host.page->ipc);
		Grant g;
		auto clock = timeline (257);
		CHECK (client.reserve (t, clock, n, g) == Status::Ok);
		for (unsigned c = 0; c < 2; ++c) {
			std::fill_n (g.input.audio->audio[c], n, 0.f);
			std::fill_n (g.extra->key[c], n, 0.f);
		}
		Adapter::Events basic (*g.input.bank, n, clock, true);
		Notes notes (basic, g.extra->source, true);
		for (unsigned i = 0; i < n; ++i) {
			if (t == 1) {
				auto e = marker (i % 2, 0);
				e.sampleOffset = i;
				e.ppqPosition = i / 24000.;
				CHECK (notes.addEvent (e) == kResultOk);
			} else {
				CHECK (g.input.midi (i, i % 2 ? 0x83 : 0x93, 48, 101, 42));
			}
		}
		CHECK (client.commit (t) == Status::Ok);
		wait_ready (client);
		Reply r;
		CHECK (client.finish (t, r) == Status::Ok && r.output.bank->count == n);
		CHECK (r.extra->result.present == UINT64_MAX);
		for (unsigned i = 0; i < n; ++i) {
			auto& meta = r.extra->result.record[i];
			auto& a = r.output.bank->notes[i];
			CHECK (a.offset == i && meta.ppq == i / 24000. && a.kind == (i % 2 ? Kind::Off : Kind::On));
			if (t == 1) {
				CHECK (meta.flags && meta.tuning && meta.length == int32 (1 - i % 2));
			} else {
				CHECK (!meta.flags && !meta.tuning && !meta.length);
				CHECK (a.channel == 3 && a.key == 48 && a.id == 42 && a.value == 101 / 127.f);
			}
		}
		end_watch ();
	}
	CHECK (!copied);
}

void limits ()
{
	auto r = route (6, 3);
	r.input[0] = 6;
	CHECK (!r.valid ());
	r = route (6, 3);
	r.output[0] = r.output[1];
	CHECK (!r.valid ());
	r = route (6, 3);
	r.tap[1] = r.tap[0];
	CHECK (!r.valid ());
	r = route (6, 3);
	r.key[0] = 2;
	CHECK (!r.valid ());
	Shared bus {};
	Sender s (bus.main);
	Input in;
	CHECK (s.reserve (1, timeline (0), 32, in, 0) == Status::Invalid);
	CHECK (s.reserve (2, timeline (0), 32, in, 7) == Status::Invalid);
	CHECK (s.reserve (3, timeline (0), 32, in, 6) == Status::Ok);
	in.audio->channels = 2;
	CHECK (s.commit (3) == Status::Invalid);
	LabIPC::Block silence {};
	Bank controls {};
	CHECK (s.silence_on_loss (32, silence, controls) && silence.channels == 6);
}
} // namespace

int main ()
{
	limits ();
	faults ();
	reuse ();
	std::puts ("main,sidechain,quantum,blocks,frames,notes,points,pcm_digest,parent_bulk_bytes,shared_bytes");
	for (unsigned channels : {1u, 2u, 6u})
		for (unsigned mode = 0; mode < 4; ++mode) matrix (channels, mode);
	int status;
	CHECK (waitpid (-1, &status, WNOHANG) == -1 && errno == ECHILD);
	std::fprintf (stderr, "PASS two native VST3 processors, PCM and full note metadata, pin routing, identical stream partitions\n");
}
