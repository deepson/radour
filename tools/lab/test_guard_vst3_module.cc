// SPDX-License-Identifier: GPL-3.0-or-later
// A single-component stereo effect using the interface headers in libs/vst3.
#include <atomic>
#include <cstring>
#include "vst3.h"
#include "pluginterfaces/vst/vstspeaker.h"
#include "test_guard_vst3_trace.h"

using namespace Steinberg;
using namespace Steinberg::Vst;

namespace {
const TUID cid = INLINE_UID (0x4441574C, 0x41424755, 0x41524456, 0x53543331);

bool same (const char* a, const char* b)
{
	return std::memcmp (a, b, sizeof (TUID)) == 0;
}

class Gain final : public IComponent, public IAudioProcessor, public IEditController
{
	std::atomic<uint32> refs {1};
	std::atomic<float> gain {0.375f};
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
		float v;
		int32 n = 0;
		if (!state || state->read (&v, sizeof v, &n) != kResultOk || n != sizeof v) return kResultFalse;
		return setParamNormalized (42, v);
	}
	tresult getState (IBStream* state) override
	{
		float v = gain.load ();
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
	tresult setupProcessing (ProcessSetup& setup) override { return canProcessSampleSize (setup.symbolicSampleSize); }
	tresult setProcessing (TBool) override { return kResultOk; }
	tresult process (ProcessData& d) override
	{
		// Track the last host automation point in each processing block.
		// The tests use stepped changes and do not claim sample interpolation.
		if (d.inputParameterChanges) {
			auto changes = d.inputParameterChanges;
			for (int32 i = 0; i < changes->getParameterCount (); ++i) {
				auto q = changes->getParameterData (i);
				if (!q || q->getParameterId () != 42 || !q->getPointCount ()) continue;
				int32 offset;
				ParamValue value;
				if (q->getPoint (q->getPointCount () - 1, offset, value) == kResultOk)
					setParamNormalized (42, value);
			}
		}
		if (!d.numSamples) return kResultOk;
		if (d.symbolicSampleSize != kSample32 || d.numInputs != 1 || d.numOutputs != 1 ||
		    d.inputs[0].numChannels != 2 || d.outputs[0].numChannels != 2) return kResultFalse;
		auto g = gain.load (std::memory_order_relaxed);
		for (int c = 0; c < 2; ++c)
			for (int i = 0; i < d.numSamples; ++i)
				d.outputs[0].channelBuffers32[c][i] = g * d.inputs[0].channelBuffers32[c][i];
		d.outputs[0].silenceFlags = d.inputs[0].silenceFlags;
		return kResultOk;
	}
	tresult setComponentState (IBStream* s) override { return setState (s); }
	int32 getParameterCount () override { return 1; }
	tresult getParameterInfo (int32 i, ParameterInfo& p) override
	{
		if (i) return kInvalidArgument;
		p = {};
		p.id = 42;
		p.title[0] = 'G';
		p.defaultNormalizedValue = 0.375;
		p.flags = ParameterInfo::kCanAutomate;
		return kResultOk;
	}
	tresult getParamStringByValue (ParamID, ParamValue, String128) override { return kResultFalse; }
	tresult getParamValueByString (ParamID, TChar*, ParamValue&) override { return kResultFalse; }
	ParamValue normalizedParamToPlain (ParamID, ParamValue v) override { return v; }
	ParamValue plainParamToNormalized (ParamID, ParamValue v) override { return v; }
	ParamValue getParamNormalized (ParamID id) override { return id == 42 ? gain.load () : 0; }
	tresult setParamNormalized (ParamID id, ParamValue v) override
	{
		if (id != 42 || !(v >= 0 && v <= 1)) return kInvalidArgument;
		gain.store (static_cast<float> (v));
		return kResultOk;
	}
	tresult setComponentHandler (IComponentHandler*) override { return kResultOk; }
	IPlugView* createView (FIDString) override
	{
		trace_guard ("vst3.view");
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
		*out = PClassInfo (cid, PClassInfo::kManyInstances, kVstAudioEffectClass, "GuardV3");
		return kResultOk;
	}
	tresult createInstance (FIDString id, FIDString iid, void** out) override
	{
		*out = nullptr;
		if (!same (id, cid)) return kInvalidArgument;
		trace_guard ("vst3.create");
		auto gain = new Gain;
		auto rv = gain->queryInterface (iid, out);
		gain->release ();
		return rv;
	}
};
}

extern "C" bool ModuleEntry (void*) { trace_guard ("vst3.entry"); return true; }
extern "C" bool ModuleExit () { return true; }
extern "C" IPluginFactory* GetPluginFactory () { return new Factory; }
__attribute__((constructor)) static void loaded () { trace_guard ("vst3.dso"); }
