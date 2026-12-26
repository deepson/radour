// SPDX-License-Identifier: GPL-3.0-or-later
// Independent sample-offset probe for test_vst3_policy. Its companion is GuardV3.
#include <atomic>
#include <cstring>
#include <iterator>
#include "vst3.h"
#include "pluginterfaces/vst/vstspeaker.h"
#include "test_guard_vst3_trace.h"
#include "test_vst3_policy_probe.h"

using namespace Steinberg;
using namespace Steinberg::Vst;

static thread_local BlockTrace* capture_blocks = nullptr;

extern "C" void policy_capture (BlockTrace* output)
{
	capture_blocks = output;
}

namespace {
const TUID cid = INLINE_UID (0x4441574C, 0x41424755, 0x41524456, 0x53543332);

bool same (const char* a, const char* b)
{
	return std::memcmp (a, b, sizeof (TUID)) == 0;
}

class Gain final : public IComponent, public IAudioProcessor, public IEditController
{
	std::atomic<uint32> refs {1};
	IComponentHandler* handler = nullptr; // Borrowed until setComponentHandler(nullptr).
	std::atomic<float> gain {0.875f};
	// Diagnostic snapshot for the first 8192-frame offline block. No I/O,
	// allocation or locking in process(). A second read retrieves the same data.
	std::atomic<int32> points {-1}, first_offset {-1}, last_offset {-1};
	std::atomic<float> first_value {-1}, last_value {-1};
	struct State {
		uint32 magic;
		float gain;
		int32 count, first, last;
		float v1, v2;
	};
	static_assert (sizeof (State) == 28);
public:
	tresult queryInterface (const TUID id, void** ptr) override
	{
		*ptr = nullptr;
		if (same (id, IComponent_iid) || same (id, FUnknown_iid) || same (id, IPluginBase_iid))
			*ptr = static_cast<IComponent*> (this);
		else if (same (id, IAudioProcessor_iid)) *ptr = static_cast<IAudioProcessor*> (this);
		else if (same (id, IEditController_iid)) *ptr = static_cast<IEditController*> (this);
		else return kNoInterface;
		addRef ();
		return kResultOk;
	}
	uint32 addRef () override { return ++refs; }
	uint32 release () override
	{
		auto n = --refs;
		if (!n) delete this;
		return n;
	}
	tresult initialize (FUnknown*) override { return kResultOk; }
	tresult terminate () override { return kResultOk; }
	tresult getControllerClassId (TUID) override { return kResultFalse; }
	tresult setIoMode (IoMode) override { return kResultOk; }
	int32 getBusCount (MediaType t, BusDirection) override { return t == kAudio ? 1 : 0; }
	tresult getBusInfo (MediaType t, BusDirection dir, int32 i, BusInfo& b) override
	{
		if (t != kAudio || i) return kInvalidArgument;
		b = {};
		b.mediaType = t;
		b.direction = dir;
		b.channelCount = 2;
		b.name[0] = dir == kInput ? 'I' : 'O';
		b.busType = kMain;
		b.flags = BusInfo::kDefaultActive;
		return kResultOk;
	}
	tresult getRoutingInfo (RoutingInfo&, RoutingInfo&) override { return kNotImplemented; }
	tresult activateBus (MediaType t, BusDirection, int32 i, TBool) override
	{ return t == kAudio && i == 0 ? kResultOk : kInvalidArgument; }
	tresult setActive (TBool) override { return kResultOk; }
	tresult setState (IBStream* state) override
	{
		State v {};
		int32 n = 0;
		if (!state || state->read (&v, sizeof v, &n) != kResultOk || n != sizeof v || v.magic != 0x37534f50)
			return kResultFalse;
		return setParamNormalized (73, v.gain);
	}
	tresult getState (IBStream* state) override
	{
		State v {0x37534f50, gain.load (), points.load (), first_offset.load (),
		         last_offset.load (), first_value.load (), last_value.load ()};
		int32 n = 0;
		return state && state->write (&v, sizeof v, &n) == kResultOk && n == sizeof v ? kResultOk : kResultFalse;
	}
	tresult setBusArrangements (SpeakerArrangement* in, int32 n, SpeakerArrangement* out, int32 m) override
	{
		return n == 1 && m == 1 && *in == SpeakerArr::kStereo && *out == SpeakerArr::kStereo
		           ? kResultOk : kResultFalse;
	}
	tresult getBusArrangement (BusDirection, int32 i, SpeakerArrangement& a) override
	{
		a = SpeakerArr::kStereo;
		return i ? kInvalidArgument : kResultOk;
	}
	tresult canProcessSampleSize (int32 s) override { return s == kSample32 ? kResultOk : kResultFalse; }
	uint32 getLatencySamples () override { return 0; }
	uint32 getTailSamples () override { return 0; }
	tresult setupProcessing (ProcessSetup& setup) override
	{
		// During synchronous bounce preparation Dummy is already blocked.
		// Send one controller gesture before the first block, never from process().
		if (capture_blocks && capture_blocks->gui_edit && !capture_blocks->edit_sent &&
		    setup.maxSamplesPerBlock == 8192) {
			if (!handler || handler->beginEdit (73) != kResultOk ||
			    handler->performEdit (73, 0.9375) != kResultOk || handler->endEdit (73) != kResultOk)
				return kResultFalse;
			capture_blocks->edit_sent = true;
		}
		return canProcessSampleSize (setup.symbolicSampleSize);
	}
	tresult setProcessing (TBool) override { return kResultOk; }
	tresult process (ProcessData& d) override
	{
		if (!d.numSamples) return kResultOk;
		if (d.symbolicSampleSize != kSample32 || d.numInputs != 1 || d.numOutputs != 1 ||
		    d.inputs[0].numChannels != 2 || d.outputs[0].numChannels != 2) return kResultFalse;
		auto changes = d.inputParameterChanges;
		IParamValueQueue* queue = nullptr;
		for (int32 i = 0; changes && i < changes->getParameterCount (); ++i) {
			auto q = changes->getParameterData (i);
			if (q && q->getParameterId () == 73) queue = q;
		}
		auto count = queue ? queue->getPointCount () : 0;
		bool const capture = d.numSamples == 8192 && points.load () < 0;
		float g = gain.load ();
		BlockTrace::Block* block = nullptr;
		if (capture_blocks) {
			auto index = capture_blocks->used++;
			if (index < std::size (capture_blocks->blocks)) {
				block = &capture_blocks->blocks[index];
				block->frames = d.numSamples;
				block->count = count;
				block->initial = g;
			}
		}
		int32 pos = 0;
		auto apply_until = [&] (int32 end, double next) {
			// Steinberg IParamValueQueue: the previous value applies at
			// pos - 1, including -1 before the first point of the buffer.
			if (pos == end) return;
			int32 const previous = pos - 1;
			double const slope = (next - g) / (end - pos);
			for (; pos < end; ++pos) {
				double const scale = g + (pos - previous) * slope;
				for (int c = 0; c < 2; ++c)
					d.outputs[0].channelBuffers32[c][pos] = scale * d.inputs[0].channelBuffers32[c][pos];
			}
		};
		// Identical host queues drive linear interpolation or sample and hold.
		for (int32 i = 0; i < count; ++i) {
			int32 offset;
			ParamValue value;
			if (queue->getPoint (i, offset, value) != kResultOk) continue;
			if (block && static_cast<unsigned> (i) < std::size (block->points))
				block->points[i] = {offset, static_cast<float> (value)};
			if (capture) {
				if (!i) { first_offset = offset; first_value = value; }
				last_offset = offset;
				last_value = value;
			}
			if (offset < pos || offset >= d.numSamples) continue;
			if (capture_blocks && capture_blocks->interpolate)
				apply_until (offset + 1, value);
			else
				apply_until (offset, g);
			g = static_cast<float> (value);
		}
		apply_until (d.numSamples, g);
		if (capture) points = count;
		gain.store (g);
		d.outputs[0].silenceFlags = d.inputs[0].silenceFlags;
		return kResultOk;
	}
	tresult setComponentState (IBStream* s) override { return setState (s); }
	int32 getParameterCount () override { return 1; }
	tresult getParameterInfo (int32 i, ParameterInfo& p) override
	{
		if (i) return kInvalidArgument;
		p = {};
		p.id = 73;
		p.title[0] = 'G';
		p.defaultNormalizedValue = 0.875;
		p.flags = ParameterInfo::kCanAutomate;
		return kResultOk;
	}
	tresult getParamStringByValue (ParamID, ParamValue, String128) override { return kResultFalse; }
	tresult getParamValueByString (ParamID, TChar*, ParamValue&) override { return kResultFalse; }
	ParamValue normalizedParamToPlain (ParamID, ParamValue v) override { return v; }
	ParamValue plainParamToNormalized (ParamID, ParamValue v) override { return v; }
	ParamValue getParamNormalized (ParamID id) override { return id == 73 ? gain.load () : 0; }
	tresult setParamNormalized (ParamID id, ParamValue v) override
	{
		if (id != 73 || !(v >= 0 && v <= 1)) return kInvalidArgument;
		gain.store (static_cast<float> (v));
		return kResultOk;
	}
	tresult setComponentHandler (IComponentHandler* h) override { handler = h; return kResultOk; }
	IPlugView* createView (FIDString) override
	{
		trace_guard ("points.view");
		return nullptr; // Test the query only. Never create an editor.
	}
};

class Factory final : public IPluginFactory
{
	std::atomic<uint32> refs {1};
public:
	tresult queryInterface (const TUID id, void** ptr) override
	{
		*ptr = nullptr;
		if (!same (id, IPluginFactory_iid) && !same (id, FUnknown_iid)) return kNoInterface;
		*ptr = static_cast<IPluginFactory*> (this);
		addRef ();
		return kResultOk;
	}
	uint32 addRef () override { return ++refs; }
	uint32 release () override
	{
		auto n = --refs;
		if (!n) delete this;
		return n;
	}
	tresult getFactoryInfo (PFactoryInfo* out) override
	{
		*out = PFactoryInfo ("DAWLab", "", "", 0);
		return kResultOk;
	}
	int32 countClasses () override { return 1; }
	tresult getClassInfo (int32 i, PClassInfo* out) override
	{
		if (i) return kInvalidArgument;
		*out = PClassInfo (cid, PClassInfo::kManyInstances, kVstAudioEffectClass, "PointsV3");
		return kResultOk;
	}
	tresult createInstance (FIDString id, FIDString iid, void** out) override
	{
		*out = nullptr;
		if (!same (id, cid)) return kInvalidArgument;
		trace_guard ("points.create");
		auto gain = new Gain;
		auto rv = gain->queryInterface (iid, out);
		gain->release ();
		return rv;
	}
};
}

extern "C" bool ModuleEntry (void*) { trace_guard ("points.entry"); return true; }
extern "C" bool ModuleExit () { return true; }
extern "C" IPluginFactory* GetPluginFactory () { return new Factory; }
__attribute__((constructor)) static void loaded () { trace_guard ("points.dso"); }
