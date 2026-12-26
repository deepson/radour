// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once
#include "vst_ipc.h"
#include <pluginterfaces/vst/ivstaudioprocessor.h>
#include <pluginterfaces/vst/ivstevents.h>
#include <pluginterfaces/vst/ivstparameterchanges.h>
#include <pluginterfaces/vst/ivstprocesscontext.h>
#include <cstring>

namespace LabVst {
namespace Adapter {
using namespace Steinberg;
using namespace Steinberg::Vst;

// Host-owned, borrowed only during process(). No SDK pointers cross processes.
template<class Interface>
struct Borrowed : Interface {
	explicit Borrowed (const int8* id) : iid_bytes (id) {}
	const int8* iid_bytes;
	uint32 refs = 1;
	uint32 PLUGIN_API addRef () override { return ++refs; }
	uint32 PLUGIN_API release () override { return --refs; }
	tresult PLUGIN_API queryInterface (const TUID id, void** obj) override
	{
		if (!obj) return kInvalidArgument;
		if (std::memcmp (iid_bytes, id, 16) && std::memcmp (FUnknown_iid, id, 16)) {
			*obj = nullptr;
			return kNoInterface;
		}
		*obj = static_cast<Interface*> (this);
		addRef ();
		return kResultOk;
	}
};

struct Events final : Borrowed<IEventList> {
	Bank& bank;
	unsigned n;
	Transport const& clock;
	bool output;
	unsigned base, first = 0, end = 0;
	Events (Bank& b, unsigned frames, Transport const& t, bool out, unsigned start = 0)
		: Borrowed (IEventList_iid), bank (b), n (frames), clock (t), output (out), base (start)
	{
		while (first < b.count && b.notes[first].offset < base) ++first;
		end = first;
		while (end < b.count && b.notes[end].offset < base + n) ++end;
	}

	int32 PLUGIN_API getEventCount () override { return (output ? bank.count : end) - first; }
	tresult PLUGIN_API getEvent (int32 index, Event& e) override
	{
		if (index < 0 || index >= getEventCount ()) return kInvalidArgument;
		auto const& a = bank.notes[first + index];
		e = {};
		e.sampleOffset = a.offset - base;
		e.ppqPosition = clock.ppq + (clock.playing ? e.sampleOffset * clock.tempo / (60. * clock.rate) : 0.);
		switch (a.kind) {
		case Kind::On:
			e.type = Event::kNoteOnEvent;
			e.noteOn = {a.channel, a.key, 0.f, a.value, 0, a.id};
			break;
		case Kind::Off:
			e.type = Event::kNoteOffEvent;
			e.noteOff = {a.channel, a.key, a.value, a.id, 0.f};
			break;
		case Kind::CC:
			e.type = Event::kLegacyMIDICCOutEvent;
			e.midiCCOut = {a.key, int8 (a.channel), int8 (a.value * 127 + .5f), 0};
			break;
		}
		return kResultOk;
	}

	tresult PLUGIN_API addEvent (Event& e) override
	{
		if (!output) return kResultFalse;
		if (!e.busIndex && e.sampleOffset >= 0 && unsigned (e.sampleOffset) < n) {
			auto offset = uint16_t (base + e.sampleOffset);
			if (e.type == Event::kLegacyMIDICCOutEvent) {
				auto& a = e.midiCCOut;
				if (bank.note (base + n, {-1, a.value / 127.f, offset, uint8_t (a.channel), a.controlNumber, Kind::CC}))
					return kResultOk;
			} else if (e.type == Event::kNoteOnEvent || e.type == Event::kNoteOffEvent) {
				auto emit = [&] (auto& a, Kind k) {
					return a.channel >= 0 && a.channel < 16 && a.pitch >= 0 && a.pitch < 128 &&
					       bank.note (base + n, {a.noteId, a.velocity, offset, uint8_t (a.channel), uint8_t (a.pitch), k});
				};
				if (e.type == Event::kNoteOnEvent ? emit (e.noteOn, Kind::On) : emit (e.noteOff, Kind::Off))
					return kResultOk;
			}
		}
		bank.bad = true;
		return kResultFalse;
	}
};

struct Values final : Borrowed<IParamValueQueue> {
	Values () : Borrowed (IParamValueQueue_iid) {}
	Queue* q;
	Bank* writable;
	unsigned frames, base, first, end;
	ParamID PLUGIN_API getParameterId () override { return q->id; }
	int32 PLUGIN_API getPointCount () override { return (writable ? q->count : end) - first; }
	tresult PLUGIN_API getPoint (int32 i, int32& offset, ParamValue& v) override
	{
		if (i < 0 || i >= getPointCount ()) return kInvalidArgument;
		offset = q->offsets[first + i] - base;
		v = q->values[first + i];
		return kResultOk;
	}
	tresult PLUGIN_API addPoint (int32 offset, ParamValue v, int32& index) override
	{
		if (!writable) return kResultFalse;
		if (offset < 0 || unsigned (offset) >= frames || !q->add (base + frames, base + offset, v)) {
			writable->bad = true;
			return kResultFalse;
		}
		index = getPointCount () - 1;
		return kResultOk;
	}
};

struct Changes final : Borrowed<IParameterChanges> {
	Bank& bank;
	Values views[queues];
	bool output;
	unsigned base, n, visible = 0;
	Changes (Bank& b, unsigned frames, bool out, unsigned start = 0)
		: Borrowed (IParameterChanges_iid), bank (b), output (out), base (start), n (frames)
	{
		if (output) return;
		for (unsigned j = 0; j < b.used; ++j) {
			auto& q = b.params[j];
			unsigned first = 0;
			while (first < q.count && q.offsets[first] < base) ++first;
			unsigned end = first;
			while (end < q.count && q.offsets[end] < base + n) ++end;
			if (first < end) expose (q, first, end);
		}
	}
	void expose (Queue& q, unsigned first, unsigned end)
	{
		auto& v = views[visible++];
		v.q = &q;
		v.writable = output ? &bank : nullptr;
		v.frames = n;
		v.base = base;
		v.first = first;
		v.end = end;
	}
	int32 PLUGIN_API getParameterCount () override { return visible; }
	IParamValueQueue* PLUGIN_API getParameterData (int32 i) override
	{
		return i >= 0 && unsigned (i) < visible ? &views[i] : nullptr;
	}
	IParamValueQueue* PLUGIN_API addParameterData (const ParamID& id, int32& i) override
	{
		if (!output) return nullptr;
		for (i = 0; unsigned (i) < visible; ++i) {
			if (views[i].q->id == id) return &views[i];
		}
		int slot = bank.queue (id);
		if (slot < 0) return nullptr;
		auto& q = bank.params[slot];
		expose (q, q.count, q.count);
		return &views[i];
	}
};

using Process = bool (*) (ProcessData&, uint64_t, void*) noexcept;

// Host checked the full block and source bank. Each call sees only its
// local offsets. Append output into a separate bank in block coordinates.
inline bool
run_slice (Transport t, LabIPC::Block& b, Bank& input, Bank& output, unsigned base, unsigned frames,
           uint64_t epoch, Process process, void* state) noexcept
{
	if (&input == &output || !process || !frames || frames > b.frames || base > b.frames - frames || b.frames > LabIPC::max_frames ||
	    !b.channels || b.channels > LabIPC::max_channels || !t.valid (b.frames)) return false;
	if (t.playing) {
		t.sample += base;
		t.ppq += base * t.tempo / (60. * t.rate);
	}
	ProcessContext ctx {};
	ctx.sampleRate = t.rate;
	ctx.projectTimeSamples = t.sample;
	ctx.projectTimeMusic = t.ppq;
	ctx.tempo = t.tempo;
	ctx.timeSigNumerator = t.numerator;
	ctx.timeSigDenominator = t.denominator;
	ctx.state = ProcessContext::kProjectTimeMusicValid | ProcessContext::kTempoValid | ProcessContext::kTimeSigValid;
	if (t.playing) ctx.state |= ProcessContext::kPlaying;
	if (t.recording) ctx.state |= ProcessContext::kRecording;
	Events notes (input, frames, t, false, base), responses (output, frames, t, true, base);
	Changes parameters (input, frames, false, base), feedback (output, frames, true, base);
	float* channels[LabIPC::max_channels];
	for (unsigned c = 0; c < b.channels; ++c) channels[c] = b.audio[c] + base;
	AudioBusBuffers audio;
	audio.numChannels = b.channels;
	audio.channelBuffers32 = channels;
	ProcessData data;
	data.numSamples = frames;
	data.numInputs = data.numOutputs = 1;
	data.inputs = data.outputs = &audio;
	data.inputEvents = &notes;
	data.outputEvents = &responses;
	data.inputParameterChanges = &parameters;
	data.outputParameterChanges = &feedback;
	data.processContext = &ctx;
	return process (data, epoch, state) && !output.bad;
}

inline bool
run (Packet& packet, LabIPC::Block& b, uint64_t epoch, Process process, void* state) noexcept
{
	if (b.channels != 2 || b.count || !packet.input.valid (b.frames, true)) return false;
	packet.output.clear ();
	return run_slice (packet.clock, b, packet.input, packet.output, 0, b.frames, epoch, process, state) &&
	       packet.output.valid (b.frames, false);
}

// Same slot index and release/acquire publication as the existing audio ring.
class Receiver {
public:
	Receiver (Bus& b, Process fn, void* opaque)
		: bus (b), worker (b.ring), process (fn), state (opaque) {}
	bool step () noexcept
	{
		return worker.step ([] (LabIPC::Block& b, uint64_t epoch, void* self) noexcept {
			auto& r = *static_cast<Receiver*> (self);
			auto slot = r.bus.ring.done.load (std::memory_order_relaxed) % LabIPC::capacity;
			return run (r.bus.packets[slot], b, epoch, r.process, r.state);
		}, this);
	}

private:
	Bus& bus;
	LabIPC::Worker worker;
	Process process;
	void* state;
};
} // namespace Adapter
} // namespace LabVst
