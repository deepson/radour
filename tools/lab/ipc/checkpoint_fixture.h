// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once
#include "vst_checkpoint.h"
#include "vst_fixture.h"
#include "callback_guard.h"
#include <cmath>

namespace LabRecovery {
using namespace LabCheckpoint;
using LabFixture::await;

// Armed before publication of a single block. Only the matching processor
// stops, after applying events and writing the designated sample.
struct Cut {
	int64 position = -1;
	unsigned slot = 0;
	bool delay = false;
	std::atomic<uint64_t> reached {0}, resume {0};

	void hit (unsigned stage, int64 sample)
	{
		if (position != sample || slot != stage) return;
		reached.store (1, std::memory_order_release);
		if (!delay) _exit (74);
		while (!resume.load (std::memory_order_acquire)) sched_yield ();
	}
};

// Two instances of one synthetic stateful VST3 implementation. Only the
// fixture knows the encoding, topology tag and validation of its payload.
class Echo final : public IComponent, public IAudioProcessor {
	struct State {
		uint32_t version, slot;
		float gain, history[2];
		int32 held;
		float amount;
	};
	// The earlier fixture had no CC depth. Keep its exact wire layout
	// until the first CC1, and accept either layout on restart.
	static constexpr int32 v1_size = offsetof (State, amount);
	static_assert (v1_size == 24 && sizeof (State) == 28);
	State state;
	uint32 refs = 1;
	bool active = false, running = false;
public:
	std::atomic<uint64_t>* tearing = nullptr;
	bool stall = false;
	Cut* cut = nullptr;
	explicit Echo (unsigned slot) : state {1, slot, 1, {}, -1, 1} {}
	uint32 PLUGIN_API addRef () override { return ++refs; }
	uint32 PLUGIN_API release () override { return --refs; }
	tresult PLUGIN_API queryInterface (const TUID id, void** out) override
	{
		if (!out) return kInvalidArgument;
		if (!std::memcmp (id, IAudioProcessor_iid, 16)) *out = static_cast<IAudioProcessor*> (this);
		else if (!std::memcmp (id, IComponent_iid, 16) || !std::memcmp (id, FUnknown_iid, 16) ||
		         !std::memcmp (id, IPluginBase_iid, 16)) *out = static_cast<IComponent*> (this);
		else { *out = nullptr; return kNoInterface; }
		addRef ();
		return kResultOk;
	}
	tresult PLUGIN_API initialize (FUnknown*) override { return kResultOk; }
	tresult PLUGIN_API terminate () override { return kResultOk; }
	tresult PLUGIN_API getControllerClassId (TUID) override { return kResultFalse; }
	tresult PLUGIN_API setIoMode (IoMode) override { return kResultOk; }
	int32 PLUGIN_API getBusCount (MediaType t, BusDirection dir) override
	{
		return t == kAudio ? (dir == kInput ? 2 : 1 + state.slot) : 1;
	}
	tresult PLUGIN_API getBusInfo (MediaType t, BusDirection dir, int32 i, BusInfo& b) override
	{
		if (i < 0 || i >= getBusCount (t, dir)) return kInvalidArgument;
		b = {};
		b.mediaType = t;
		b.direction = dir;
		b.channelCount = t == kAudio ? 2 : 16;
		b.busType = i ? kAux : kMain;
		return kResultOk;
	}
	tresult PLUGIN_API getRoutingInfo (RoutingInfo&, RoutingInfo&) override { return kNotImplemented; }
	tresult PLUGIN_API activateBus (MediaType, BusDirection, int32, TBool) override { return kResultOk; }
	tresult PLUGIN_API setActive (TBool enabled) override { active = enabled; return kResultOk; }
	tresult PLUGIN_API getState (IBStream* stream) override
	{
		if (!stream || !active) return kResultFalse;
		auto bytes = reinterpret_cast<unsigned char*> (&state);
		int32 half = (state.version == 1 ? v1_size : int32 (sizeof (State))) / 2;
		if (stream->write (bytes, half) != kResultOk) return kResultFalse;
		if (tearing) {
			tearing->store (1);
			if (stall) for (;;) pause ();
			_exit (73);
		}
		return stream->write (bytes + half, half);
	}
	tresult PLUGIN_API setState (IBStream* stream) override
	{
		State candidate {};
		if (!stream || active || stream->read (&candidate, v1_size) != kResultOk ||
		    candidate.slot != state.slot || candidate.held < -1 ||
		    !(candidate.gain >= 0 && candidate.gain <= 1)) return kResultFalse;
		if (candidate.version == 1) candidate.amount = 1.f;
		else if (candidate.version != 2 || stream->read (&candidate.amount, sizeof (float)) != kResultOk ||
		         !(candidate.amount >= 0 && candidate.amount <= 1)) return kResultFalse;
		for (float h : candidate.history) if (!std::isfinite (h)) return kResultFalse;
		state = candidate;
		return kResultOk;
	}
	tresult PLUGIN_API setBusArrangements (SpeakerArrangement* a, int32 n, SpeakerArrangement* b, int32 m) override
	{
		return n == 2 && m == getBusCount (kAudio, kOutput) && a[0] == SpeakerArr::kStereo &&
		       a[1] == a[0] && b[0] == a[0] && (m == 1 || b[1] == a[0]) ? kResultOk : kResultFalse;
	}
	tresult PLUGIN_API getBusArrangement (BusDirection dir, int32 i, SpeakerArrangement& value) override
	{
		value = SpeakerArr::kStereo;
		return i >= 0 && i < getBusCount (kAudio, dir) ? kResultOk : kInvalidArgument;
	}
	tresult PLUGIN_API canProcessSampleSize (int32 s) override { return s == kSample32 ? kResultOk : kResultFalse; }
	uint32 PLUGIN_API getLatencySamples () override { return 0; }
	uint32 PLUGIN_API getTailSamples () override { return kInfiniteTail; }
	tresult PLUGIN_API setupProcessing (ProcessSetup& s) override { return canProcessSampleSize (s.symbolicSampleSize); }
	tresult PLUGIN_API setProcessing (TBool enabled) override { running = enabled; return kResultOk; }
	tresult PLUGIN_API process (ProcessData& d) override
	{
		if (!active || !running || d.numOutputs != getBusCount (kAudio, kOutput)) return kResultFalse;
		auto& changes = *d.inputParameterChanges;
		int32 cursor[queues] {};
		IParamValueQueue* feedback[queues] {};
		for (int32 j = 0; j < changes.getParameterCount (); ++j) {
			auto q = changes.getParameterData (j);
			int32 index;
			feedback[j] = d.outputParameterChanges->addParameterData (q->getParameterId (), index);
			if (!feedback[j]) return kResultFalse;
		}
		auto& notes = *d.inputEvents;
		int32 next = 0;
		Event note {};
		if (notes.getEventCount () && notes.getEvent (0, note) != kResultOk) return kResultFalse;
		for (int32 i = 0; i < d.numSamples; ++i) {
			for (int32 j = 0; j < changes.getParameterCount (); ++j) {
				auto q = changes.getParameterData (j);
				if (cursor[j] == q->getPointCount ()) continue;
				int32 at, index;
				double v;
				if (q->getPoint (cursor[j], at, v) != kResultOk) return kResultFalse;
				if (i != at) continue;
				if (q->getParameterId () == gain_id + state.slot) state.gain = float (v);
				if (q->getParameterId () == cc_base + 1) {
					state.version = 2;
					state.amount = float (v);
				}
				if (feedback[j]->addPoint (at, v, index) != kResultOk) return kResultFalse;
				++cursor[j];
			}
			while (next < notes.getEventCount () && i == note.sampleOffset) {
				if (note.type == Event::kNoteOnEvent) state.held = note.noteOn.noteId;
				else if (note.type == Event::kNoteOffEvent && note.noteOff.noteId == state.held) state.held = -1;
				else return kResultFalse;
				if (d.outputEvents->addEvent (note) != kResultOk) return kResultFalse;
				if (++next < notes.getEventCount () && notes.getEvent (next, note) != kResultOk) return kResultFalse;
			}
			for (unsigned c = 0; c < 2; ++c) {
				float key = d.inputs[1].channelBuffers32[c][i];
				float in = d.inputs[0].channelBuffers32[c][i] * state.gain + (state.held >= 0 ? key * state.amount : 0.f);
				auto& h = state.history[c];
				h = in + h * (state.slot ? -.375f : .625f);
				d.outputs[0].channelBuffers32[c][i] = h;
				if (state.slot) d.outputs[1].channelBuffers32[c][i] = key;
			}
			if (cut) cut->hit (state.slot, d.processContext->projectTimeSamples + i);
		}
		return kResultOk;
	}
};

struct Page {
	Cut cut;
	Shared audio;
	Mailbox control;
	std::atomic<uint64_t> published {0}, boot {0}, stop {0};
	uint64_t tear_at = 0;
	bool stall = false;
	std::atomic<uint64_t> tearing {0};
};

[[noreturn]] inline void worker (Page& page, Boundary wanted)
{
	Echo a (0), b (1);
	a.cut = b.cut = &page.cut;
	a.initialize (nullptr);
	b.initialize (nullptr);
	Route r {2, {0, 1}, {0, 1}, {0, 1}, {0, 1}};
	Chain chain (page.audio, r, a, b);
	if (!chain.activate ()) _exit (2);
	if (wanted.serial) {
		await ([&] { return page.published.load (std::memory_order_acquire) == wanted.serial; });
		auto rc = restore (page.control.staging, wanted, a, b);
		if (rc != Boot::Ready) {
			page.boot.store (uint64_t (rc));
			_exit (72);
		}
	}
	a.setActive (true);
	b.setActive (true);
	page.boot.store (uint64_t (Boot::Ready));
	uint64_t handled = 0;
	unsigned idle = 0;
	while (!page.stop.load ()) {
		auto serial = page.control.request.load (std::memory_order_acquire);
		if (serial != handled) {
			auto& ring = page.audio.main.ring;
			auto done = ring.done.load ();
			if (!done || ring.sent.load () != done || ring.retired.load () != done) _exit (3);
			auto idx = (done - 1) % capacity;
			auto& s = ring.slots[idx];
			auto& p = page.audio.main.packets[idx];
			if (!s.success || s.generation != ring.generation.load () || !p.clock.playing || p.clock.sample < 0) _exit (4);
			Boundary boundary {serial, p.ticket, uint64_t (p.clock.sample) + s.block.frames};
			b.tearing = page.tear_at == serial ? &page.tearing : nullptr;
			b.stall = page.stall;
			if (!page.control.save (boundary, a, b)) _exit (5);
			handled = serial;
		} else if (chain.step ()) idle = 0;
		else if (++idle == 4096) { idle = 0; sched_yield (); }
	}
	for (auto* e : {&a, &b}) {
		e->setProcessing (false);
		e->setActive (false);
		e->terminate ();
	}
	_exit (0);
}

struct Host {
	Page* page;
	pid_t child;
	Host (Snapshot const* state = nullptr, Boundary wanted = {}, Boot expect = Boot::Ready)
	{
		auto m = mmap (nullptr, sizeof (Page), PROT_READ | PROT_WRITE, MAP_ANONYMOUS | MAP_SHARED, -1, 0);
		CHECK (m != MAP_FAILED);
		page = new (m) Page {};
		CHECK ((state != nullptr) == (wanted.serial != 0));
		auto parent = getpid ();
		child = fork ();
		CHECK (child >= 0);
		if (!child) {
			if (prctl (PR_SET_PDEATHSIG, SIGKILL) || getppid () != parent) _exit (1);
			worker (*page, wanted);
		}
		CHECK (!madvise (m, sizeof (Page), MADV_DONTFORK));
		// Transfer only after fork. The child restores solely from this new mapping.
		if (state) {
			page->control.staging = *state;
			page->published.store (wanted.serial, std::memory_order_release);
		}
		await ([&] { return page->boot.load () != 0; });
		CHECK (page->boot.load () == uint64_t (expect));
		if (expect != Boot::Ready) {
			reap (72);
			CHECK (!page->audio.main.ring.sent.load () && !page->audio.main.ring.done.load ());
		}
	}
	void reap (int code)
	{
		int status;
		CHECK (child > 0 && waitpid (child, &status, 0) == child);
		if (code < 0) CHECK (WIFSIGNALED (status) && WTERMSIG (status) == -code);
		else CHECK (WIFEXITED (status) && WEXITSTATUS (status) == code);
		child = -1;
	}
	~Host ()
	{
		if (child > 0) { page->stop.store (1); reap (0); }
		page->~Page ();
		CHECK (!munmap (page, sizeof (Page)));
	}
};

inline void save (Mailbox& box, Boundary want, Snapshot& last)
{
	box.request.store (want.serial, std::memory_order_release);
	await ([&] { return box.ack.load () == want.serial; });
	CHECK (!box.confirm ({want.serial, want.ticket + 1, want.next_sample}, last));
	CHECK (box.confirm (want, last) && !box.confirm (want, last));
}

} // namespace LabRecovery
