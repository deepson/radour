// SPDX-License-Identifier: GPL-3.0-or-later
// Native SDK calls on the source directly. No Win32, X11 or module loader.
#include "probe.cpp"
#include <cassert>
#include <cstdio>
#include <limits>
using namespace Click;

struct Stream final : Object<Stream, IBStream> {
    unsigned char bytes[16]{};
    int32 available = 16;
    tresult PLUGIN_API read(void *p, int32 n, int32 *actual) override {
        assert(n == 16);
        std::memcpy(p, bytes, available);
        *actual = available;
        return kResultOk;
    }
    tresult PLUGIN_API write(void *p, int32 n, int32 *actual) override {
        assert(n == 16);
        std::memcpy(bytes, p, available);
        *actual = available;
        return kResultOk;
    }
    tresult PLUGIN_API seek(int64, int32, int64 *) override { return kNotImplemented; }
    tresult PLUGIN_API tell(int64 *) override { return kNotImplemented; }
    tresult PLUGIN_API queryInterface(const TUID, void **out) override { return answer(out, nullptr); }
};

struct Host final : Object<Host, IComponentHandler, IPlugFrame> {
    bool allow = false;
    int edits = 0, stage = 0;
    double last = 0;
    tresult PLUGIN_API beginEdit(ParamID id) override {
        assert(id == 101 && stage == 0);
        stage = 1;
        return kResultOk;
    }
    tresult PLUGIN_API performEdit(ParamID id, ParamValue v) override {
        assert(stage == 1 && id == 101);
        last = v;
        stage = 2;
        return kResultOk;
    }
    tresult PLUGIN_API endEdit(ParamID id) override {
        assert(stage == 2 && id == 101);
        ++edits;
        stage = 0;
        return kResultOk;
    }
    tresult PLUGIN_API restartComponent(int32) override { return kNotImplemented; }
    tresult PLUGIN_API resizeView(IPlugView *v, ViewRect *r) override {
        return allow ? v->onSize(r) : kResultFalse;
    }
    tresult PLUGIN_API queryInterface(const TUID, void **out) override { return answer(out, nullptr); }
};

struct Changes final : Object<Changes, IParameterChanges, IParamValueQueue> {
    ParamID id = 101;
    int32 count = 4;
    ParamID PLUGIN_API getParameterId() override { return id; }
    int32 PLUGIN_API getParameterCount() override { return 1; }
    int32 PLUGIN_API getPointCount() override { return count; }
    IParamValueQueue *PLUGIN_API getParameterData(int32 i) override { assert(!i); return this; }
    tresult PLUGIN_API getPoint(int32 i, int32 &pos, ParamValue &value) override {
        const int32 offsets[] = {0, 3, 5, 6};
        const double values[] = {.25, .75, 1.1, 0.};
        pos = offsets[i];
        value = values[i];
        return kResultOk;
    }
    tresult PLUGIN_API addPoint(int32, ParamValue, int32 &) override { return kNotImplemented; }
    IParamValueQueue *PLUGIN_API addParameterData(const ParamID &, int32 &) override { return nullptr; }
    tresult PLUGIN_API queryInterface(const TUID, void **out) override { return answer(out, nullptr); }
};

template<class T> T *as(FUnknown *obj, const TUID iid) {
    void *result = nullptr;
    assert(obj->queryInterface(iid, &result) == kResultOk && result);
    return static_cast<T *>(result);
}

int main() {
    assert(InitDll());
    auto factory = GetPluginFactory();
    auto f = as<IPluginFactory2>(factory, IPluginFactory2_iid);
    PFactoryInfo info;
    PClassInfo ci;
    PClassInfo2 ci2;
    assert(f->countClasses() == 1 && !f->getFactoryInfo(&info) && !strcmp(info.vendor, "DAW Lab"));
    assert(f->getClassInfo(-1, &ci) && !f->getClassInfo(0, &ci) && !f->getClassInfo2(0, &ci2));
    assert(!strcmp(ci.name, "Lab Click Probe 3") && !strcmp(ci.category, kVstAudioEffectClass));
    assert(same(ci.cid, ci2.cid) && same(ci.cid, cid));
    void *p = f;
    assert(f->createInstance(IComponent_iid, IComponent_iid, &p) != kResultOk && !p);
    assert(f->createInstance(ci.cid, IPlugView_iid, &p) != kResultOk && !p);
    assert(!f->createInstance(ci.cid, IComponent_iid, &p));
    auto component = static_cast<IComponent *>(p);
    auto controller = as<IEditController>(component, IEditController_iid);
    auto processor = as<IAudioProcessor>(component, IAudioProcessor_iid);
    auto identity = as<FUnknown>(controller, FUnknown_iid);
    assert(identity == static_cast<FUnknown *>(component));
    identity->release();
    assert(!component->initialize(nullptr));
    BusInfo bus;
    assert(!component->getBusInfo(kAudio, kInput, 0, bus) && bus.channelCount == 2);
    assert(component->getBusInfo(kAudio, kOutput, 1, bus) && !component->getBusCount(kEvent, kInput));
    SpeakerArrangement stereo = SpeakerArr::kStereo, mono = SpeakerArr::kMono;
    assert(!processor->setBusArrangements(&stereo, 1, &stereo, 1));
    assert(processor->setBusArrangements(&mono, 1, &stereo, 1));
    assert(!processor->canProcessSampleSize(kSample32) && processor->canProcessSampleSize(kSample64));
    ParameterInfo param;
    assert(controller->getParameterCount() == 1 && !controller->getParameterInfo(0, param));
    assert(param.id == 101 && param.flags & ParameterInfo::kCanAutomate);
    assert(controller->setParamNormalized(101, std::numeric_limits<double>::quiet_NaN()));
    assert(controller->setParamNormalized(100, .25) && controller->getParamNormalized(101) == 1.);
    String128 str;
    double val;
    assert(!controller->getParamStringByValue(101, .75, str));
    assert(!controller->getParamValueByString(101, str, val) && val == .75);
    assert(!controller->createView("unknown"));
    Host *host = make<Host>();
    controller->setComponentHandler(host);
    auto v = controller->createView("editor");
    assert(v && !v->isPlatformTypeSupported("HWND") && v->isPlatformTypeSupported("NSView"));
    assert(!controller->createView("editor"));
    auto scale = as<IPlugViewContentScaleSupport>(v, IPlugViewContentScaleSupport_iid);
    v->setFrame(host);
    auto view = static_cast<View *>(v);
    view->activate(RESIZE);
    ViewRect r;
    assert(view->refused && !v->getSize(&r) && r.right == 360);
    host->allow = true;
    view->activate(RESIZE);
    assert(!view->refused && !v->getSize(&r) && r.right == 540 && r.bottom == 324);
    view->activate(RESIZE);
    assert(!scale->setContentScaleFactor(1.5f) && !v->getSize(&r) && r.right == 540);
    assert(scale->setContentScaleFactor(0.f) && scale->setContentScaleFactor(4.f));
    ViewRect bad(0, 0, 20, 2);
    assert(v->onSize(&bad));
    auto click = [&](int x, int y, int ex, int ey) {
        view->mouse.pressed = hit(x, y, r.right, r.bottom);
        view->activate(release_button(&view->mouse, ex, ey, r.right, r.bottom));
    };
    click(186, 96, 186, 96);
    click(111, 96, 429, 96);
    click(-1, 20, 111, 96);
    assert(!host->edits && !view->mouse.clicks);
    click(111, 228, 111, 228);
    assert(host->edits == 1 && !host->stage && host->last == .75 && view->mouse.y == 228);
    ViewRect moved(88, 42, 628, 366);
    assert(!v->onSize(&moved) && view->mouse.clicks == 1 && view->mouse.y == 228);
    assert(!scale->setContentScaleFactor(1.f) && !v->getSize(&r) && r.right == 360);
    click(123, 64, 123, 64);
    click(124, 64, 124, 64);
    assert(host->edits == 2 && host->last == .25 && controller->getParamNormalized(101) == .25);
    Stream *stream = make<Stream>();
    assert(!component->getState(stream));
    controller->setParamNormalized(101, 1.);
    stream->available = 15;
    assert(component->setState(stream));
    stream->available = 16;
    for (auto &b : stream->bytes) {
        b ^= 1;
        assert(component->setState(stream) && controller->getParamNormalized(101) == 1.);
        b ^= 1;
    }
    assert(!controller->setComponentState(stream) && controller->getParamNormalized(101) == .25);
    assert(!f->createInstance(ci.cid, IEditController_iid, &p));
    auto other = static_cast<IEditController *>(p);
    assert(other->getParamNormalized(101) == 1. && !other->setState(stream) && other->getParamNormalized(101) == .25);
    other->release();
    stream->release();

    auto changes = make<Changes>();
    ProcessData data;
    data.inputParameterChanges = changes;
    data.numSamples = 8;
    assert(processor->process(data) != kResultOk);
    float l[8], right[8];
    for (int i = 0; i < 8; ++i) { l[i] = 1; right[i] = -2; }
    float *buffers[] = {l, right};
    AudioBusBuffers io;
    io.channelBuffers32 = buffers;
    io.numChannels = 2;
    data.inputs = data.outputs = &io;
    data.numInputs = data.numOutputs = 1;
    assert(!processor->process(data));
    for (int i = 0; i < 8; ++i) {
        float g = i < 3 ? .25f : i < 6 ? .75f : 0.f;
        assert(l[i] == g && right[i] == -2*g);
    }
    data.numSamples = data.numInputs = data.numOutputs = 0;
    data.inputs = data.outputs = nullptr;
    changes->id = 999;
    assert(!processor->process(data) && !controller->getParamNormalized(101));
    changes->id = 101;
    assert(!processor->process(data) && controller->getParamNormalized(101) == .25);
    assert(host->edits == 2);
    changes->release();
    scale->release();
    assert(!v->release());
    auto reopened = controller->createView("editor");
    assert(reopened && !reopened->getSize(&r) && r.right == 360 && controller->getParamNormalized(101) == .25);
    reopened->release();
    component->terminate();
    assert(!host->release());
    processor->release();
    controller->release();
    assert(!component->release());
    f->release();
    assert(!factory->release());
    assert(ExitDll());
    puts("PASS native VST3 interfaces, clicks, scaling, automation, stereo, state and reference lifetimes");
}
