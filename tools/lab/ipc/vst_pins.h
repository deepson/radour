// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once

#include "vst_adapter.h"

namespace LabPins {
using namespace LabVst;
using namespace Steinberg;
using namespace Steinberg::Vst;
using LabIPC::max_channels;
using LabIPC::max_frames;
constexpr unsigned capacity = LabIPC::capacity;

// Physical planes are selected once at activation. Input fan-out is legal.
// Output planes must be unique. A missing key pin gets a private zero plane.
struct Route {
	unsigned channels;
	unsigned input[max_channels], output[max_channels];
	int key[2];
	unsigned tap[2];

	bool valid () const noexcept
	{
		if (channels != 1 && channels != 2 && channels != 6) return false;
		unsigned used = 0;
		for (unsigned i = 0; i < channels; ++i) {
			if (input[i] >= channels || output[i] >= channels || (used & (1u << output[i]))) return false;
			used |= 1u << output[i];
		}
		return key[0] >= -1 && key[0] < 2 && key[1] >= -1 && key[1] < 2 &&
		       tap[0] < 2 && tap[1] < 2 && tap[0] != tap[1];
	}

	SpeakerArrangement arrangement () const noexcept
	{
		return channels == 1 ? SpeakerArr::kMono : channels == 2 ? SpeakerArr::kStereo : SpeakerArr::k51;
	}
};

// Pointer-free extension of the short MIDI representation in LabVst::Bank.
struct Detail {
	double ppq;
	float tuning;
	int32 length;
	uint16 flags;
};
struct Metadata {
	static_assert (LabVst::events <= 64);
	uint64_t present; // raw MIDI notes have no VST3 metadata
	Detail record[LabVst::events];
};
struct Extra {
	alignas (64) float key[2][max_frames];
	alignas (64) float tap[2][max_frames];
	Metadata source, result;
	uint64_t ticket;
	uint64_t silence;
};
static_assert (std::is_trivially_copyable_v<Extra>);
struct Shared {
	Bus main;
	Extra slots[capacity]; // published and retired by the same SPSC counters
};

struct Notes final : Adapter::Borrowed<IEventList> {
	IEventList& list;
	Metadata& meta;
	bool write;
	Notes (IEventList& l, Metadata& m, bool w) : Borrowed (IEventList_iid), list (l), meta (m), write (w) {}
	int32 PLUGIN_API getEventCount () override { return list.getEventCount (); }
	tresult PLUGIN_API getEvent (int32 i, Event& e) override
	{
		auto rc = list.getEvent (i, e);
		if (rc != kResultOk || !(meta.present & (uint64_t (1) << i))) return rc;
		auto& d = meta.record[i];
		e.flags = d.flags;
		e.ppqPosition = d.ppq;
		if (e.type == Event::kNoteOnEvent) {
			e.noteOn.tuning = d.tuning;
			e.noteOn.length = d.length;
		} else if (e.type == Event::kNoteOffEvent) {
			e.noteOff.tuning = d.tuning;
		}
		return kResultOk;
	}
	tresult PLUGIN_API addEvent (Event& e) override
	{
		if (!write || (e.type != Event::kNoteOnEvent && e.type != Event::kNoteOffEvent)) return kResultFalse;
		auto i = list.getEventCount ();
		auto rc = list.addEvent (e);
		if (rc != kResultOk) return rc;
		meta.present |= uint64_t (1) << i;
		bool on = e.type == Event::kNoteOnEvent;
		meta.record[i] = {e.ppqPosition, on ? e.noteOn.tuning : e.noteOff.tuning,
		                  on ? e.noteOn.length : 0, e.flags};
		return kResultOk;
	}
};

// Same lifetime as Sender: write directly into the granted slot, stop using
// it at commit, read only after finish succeeds and before the next reserve.
struct Grant {
	Input input;
	Extra* extra;
};
struct Reply {
	Output output;
	Extra const* extra;
};

class Client {
public:
	Client (Shared& bus, unsigned width) : shared (&bus), sender (bus.main), channels (width) {}
	Status reserve (uint64_t ticket, Transport clock, unsigned n, Grant& g) noexcept
	{
		g = {};
		auto rc = sender.reserve (ticket, clock, n, g.input, channels);
		if (rc != Status::Ok) return rc;
		auto slot = shared->main.ring.sent.load (std::memory_order_relaxed) % capacity;
		g.extra = current = &shared->slots[slot];
		current->ticket = ticket;
		current->source.present = 0;
		return Status::Ok;
	}
	Status commit (uint64_t ticket) noexcept { return sender.commit (ticket); }
	bool ready () const noexcept { return sender.ready (); }
	Status finish (uint64_t ticket, Reply& r) noexcept
	{
		r = {};
		Output o;
		auto rc = sender.finish (ticket, o);
		if (rc != Status::Ok) return rc;
		if (current->ticket != ticket) {
			sender.seek ();
			return Status::Rejected;
		}
		r = {o, current};
		return Status::Ok;
	}
	void disconnect () noexcept
	{
		sender.disconnect ();
		shared = nullptr;
		current = nullptr;
	}
	bool attach (Shared& replacement) noexcept
	{
		if (!sender.attach (replacement.main)) return false;
		shared = &replacement;
		return true;
	}
	bool panic (Bank& b) noexcept { return sender.take_panic (b); }

private:
	Shared* shared;
	Sender sender;
	unsigned channels;
	Extra* current = nullptr;
};

// The native processors and the intermediate audio and events live only
// in the worker. No parent transfer between stages and no shared vtables.
class Chain {
public:
	Chain (Shared& m, Route pins, IAudioProcessor& a, IAudioProcessor& b)
		: memory (m), worker (m.main.ring), route (pins), processors {&a, &b} {}

	bool activate ()
	{
		if (!route.valid ()) return false;
		for (unsigned i = 0; i < 2; ++i) {
			auto& proc = *processors[i];
			SpeakerArrangement ins[] = {route.arrangement (), SpeakerArr::kStereo};
			SpeakerArrangement outs[] = {route.arrangement (), SpeakerArr::kStereo};
			ProcessSetup setup {kRealtime, kSample32, max_frames, 48000};
			if (proc.setBusArrangements (ins, 2, outs, i + 1) != kResultOk ||
			    proc.canProcessSampleSize (kSample32) != kResultOk ||
			    proc.setupProcessing (setup) != kResultOk || proc.getLatencySamples ()) return false;
		}
		return true;
	}

	bool step () noexcept
	{
		return worker.step ([] (LabIPC::Block& b, uint64_t epoch, void* opaque) noexcept {
			auto& self = *static_cast<Chain*> (opaque);
			auto slot = self.memory.main.ring.done.load (std::memory_order_relaxed) % capacity;
			return self.process (b, epoch, self.memory.main.packets[slot], self.memory.slots[slot]);
		}, this);
	}

private:
	struct Binding {
		Chain& owner;
		Extra& extra;
		Metadata& in;
		Metadata& out;
		unsigned stage;
	};

	static bool bind (ProcessData& original, uint64_t, void* opaque) noexcept
	{
		ProcessData data = original; // keep all native bus and event views local to this call
		auto& link = *static_cast<Binding*> (opaque);
		auto& self = link.owner;
		auto& route = self.route;
		auto& extra = link.extra;
		bool post = link.stage == 1;
		float* input[max_channels];
		float* output[max_channels];
		float* key[2];
		float* tap[2];
		auto main = data.inputs[0].channelBuffers32;
		for (unsigned c = 0; c < route.channels; ++c) {
			input[c] = post ? self.work[c] : main[route.input[c]];
			output[c] = post ? main[route.output[c]] : self.work[c];
		}
		AudioBusBuffers ins[2], outs[2];
		for (unsigned c = 0; c < 2; ++c) {
			int pin = route.key[c];
			key[c] = pin < 0 ? self.zeros[c] : extra.key[pin];
			if (pin < 0) ins[1].silenceFlags |= uint64_t (1) << c;
			tap[c] = extra.tap[route.tap[c]];
		}
		ins[0].numChannels = outs[0].numChannels = route.channels;
		ins[0].channelBuffers32 = input;
		outs[0].channelBuffers32 = output;
		ins[1].numChannels = outs[1].numChannels = 2;
		ins[1].channelBuffers32 = key;
		outs[1].channelBuffers32 = tap;
		Notes events_in (*data.inputEvents, link.in, false);
		Notes events_out (*data.outputEvents, link.out, true);
		data.numInputs = 2;
		data.numOutputs = post ? 2 : 1;
		data.inputs = ins;
		data.outputs = outs;
		data.inputEvents = &events_in;
		data.outputEvents = &events_out;
		if (self.processors[link.stage]->process (data) != kResultOk) return false;
		if (post) {
			extra.silence = 0;
			for (unsigned c = 0; c < 2; ++c) {
				if (outs[1].silenceFlags & (1u << c)) extra.silence |= 1u << route.tap[c];
			}
		}
		return true;
	}

	bool process (LabIPC::Block& audio, uint64_t epoch, Packet& p, Extra& extra) noexcept
	{
		if (audio.channels != route.channels || audio.count || p.ticket != extra.ticket ||
		    p.clock.rate != 48000 || !p.input.valid (audio.frames, true)) return false;
		if (epoch != generation) {
			for (auto* proc : processors) {
				if (generation && proc->setProcessing (false) != kResultOk) return false;
				if (proc->setProcessing (true) != kResultOk) return false;
			}
			generation = epoch;
		}
		middle.clear ();
		details.present = extra.result.present = 0;
		p.output.clear ();
		Binding a {*this, extra, extra.source, details, 0};
		Binding b {*this, extra, details, extra.result, 1};
		return Adapter::run_slice (p.clock, audio, p.input, middle, 0, audio.frames, epoch, bind, &a) &&
		       middle.valid (audio.frames, true) &&
		       Adapter::run_slice (p.clock, audio, middle, p.output, 0, audio.frames, epoch, bind, &b) &&
		       p.output.valid (audio.frames, false);
	}

	Shared& memory;
	LabIPC::Worker worker;
	Route route;
	IAudioProcessor* processors[2];
	uint64_t generation = 0;
	alignas (64) float work[max_channels][max_frames];
	alignas (64) float zeros[2][max_frames] {};
	Bank middle;
	Metadata details;
};
} // namespace LabPins
