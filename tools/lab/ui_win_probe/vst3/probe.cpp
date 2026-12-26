// SPDX-License-Identifier: GPL-3.0-or-later
// One combined VST3 component/controller, one independently retained view.
#include "abi.h"
#include "../layout.h"
#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
extern "C" IMAGE_DOS_HEADER __ImageBase;
#define EXPORT extern "C" __declspec(dllexport)
#else
#include <cstdlib>
#define EXPORT extern "C"
#endif

namespace Click {
static_assert(sizeof(TUID) == 16 && sizeof(TChar) == 2 && sizeof(void*) == 8);
static_assert(std::atomic<double>::is_always_lock_free);

template<class T, class... Args> T *make(Args... args) {
#ifdef _WIN32
    void *p = HeapAlloc(GetProcessHeap(), 0, sizeof(T));
#else
    void *p = std::malloc(sizeof(T));
#endif
    return p ? new(p) T(args...) : nullptr;
}

template<class T, class... Bases> struct Object : Bases... {
    std::atomic<uint32> refs{1};
    uint32 PLUGIN_API addRef() override { return ++refs; }
    uint32 PLUGIN_API release() override {
        uint32 n = --refs;
        if (!n) {
            T *p = static_cast<T *>(this);
            p->~T();
#ifdef _WIN32
            HeapFree(GetProcessHeap(), 0, p);
#else
            std::free(p);
#endif
        }
        return n;
    }
    tresult answer(void **out, void *ptr) {
        if (!out) return kInvalidArgument;
        *out = ptr;
        if (!ptr) return kNoInterface;
        addRef();
        return kResultOk;
    }
};

static void text(TChar *dst, const char *src) {
    while (*src) *dst++ = *src++;
    *dst = 0;
}

struct View;
struct Plugin final : Object<Plugin, IComponent, IAudioProcessor, IEditController> {
    std::atomic<double> gain{1.};
    IComponentHandler *handler = nullptr;
    View *view = nullptr; // non-owning, UI thread
    ~Plugin() { setComponentHandler(nullptr); }
    tresult PLUGIN_API queryInterface(const TUID id, void **out) override {
        if (same(id, FUnknown_iid) || same(id, IPluginBase_iid) || same(id, IComponent_iid))
            return answer(out, static_cast<IComponent *>(this));
        if (same(id, IEditController_iid)) return answer(out, static_cast<IEditController *>(this));
        if (same(id, IAudioProcessor_iid)) return answer(out, static_cast<IAudioProcessor *>(this));
        return answer(out, nullptr);
    }
    tresult PLUGIN_API initialize(FUnknown *) override { return kResultOk; }
    tresult PLUGIN_API terminate() override { return setComponentHandler(nullptr); }
    tresult PLUGIN_API getControllerClassId(TUID) override { return kResultFalse; }
    tresult PLUGIN_API setIoMode(IoMode) override { return kResultOk; }
    int32 PLUGIN_API getBusCount(MediaType type, BusDirection dir) override {
        return type == kAudio && (dir == kInput || dir == kOutput);
    }
    tresult PLUGIN_API getBusInfo(MediaType t, BusDirection dir, int32 i, BusInfo &b) override {
        if (i || !getBusCount(t, dir)) return kInvalidArgument;
        b = {};
        b.mediaType = t;
        b.direction = dir;
        b.channelCount = 2;
        b.busType = kMain;
        b.flags = BusInfo::kDefaultActive;
        text(b.name, dir == kInput ? "Input" : "Output");
        return kResultOk;
    }
    tresult PLUGIN_API getRoutingInfo(RoutingInfo &, RoutingInfo &) override { return kNotImplemented; }
    tresult PLUGIN_API activateBus(MediaType t, BusDirection dir, int32 i, TBool) override {
        return !i && getBusCount(t, dir) ? kResultOk : kInvalidArgument;
    }
    tresult PLUGIN_API setActive(TBool) override { return kResultOk; }

    // One little-endian 16-byte record. Truncation and invalid values
    // must not change the previous parameter or trigger a host gesture.
    tresult PLUGIN_API getState(IBStream *stream) override {
        double g = gain.load();
        uint64 state[2] = {};
        std::memcpy(&state[0], &g, 8);
        state[1] = state[0] ^ 0x314b43494c433356ULL;
        int32 n = 0;
        return stream && stream->write(state, 16, &n) == kResultOk && n == 16 ? kResultOk : kResultFalse;
    }
    tresult PLUGIN_API setState(IBStream *stream) override {
        uint64 state[2];
        int32 n = 0;
        if (!stream || stream->read(state, 16, &n) != kResultOk || n != 16 ||
            (state[0] ^ state[1]) != 0x314b43494c433356ULL) return kResultFalse;
        double g;
        std::memcpy(&g, state, 8);
        return setParamNormalized(gainId, g);
    }
    tresult PLUGIN_API setComponentState(IBStream *s) override { return setState(s); }

    tresult PLUGIN_API setBusArrangements(SpeakerArrangement *in, int32 ni,
                                          SpeakerArrangement *out, int32 no) override {
        return in && out && ni == 1 && no == 1 && *in == SpeakerArr::kStereo &&
               *out == SpeakerArr::kStereo ? kResultOk : kResultFalse;
    }
    tresult PLUGIN_API getBusArrangement(BusDirection dir, int32 i, SpeakerArrangement &arr) override {
        if (i || !getBusCount(kAudio, dir)) return kInvalidArgument;
        arr = SpeakerArr::kStereo;
        return kResultOk;
    }
    tresult PLUGIN_API canProcessSampleSize(int32 size) override {
        return size == kSample32 ? kResultOk : kResultFalse;
    }
    uint32 PLUGIN_API getLatencySamples() override { return 0; }
    uint32 PLUGIN_API getTailSamples() override { return 0; }
    tresult PLUGIN_API setupProcessing(ProcessSetup &setup) override {
        return canProcessSampleSize(setup.symbolicSampleSize);
    }
    tresult PLUGIN_API setProcessing(TBool) override { return kResultOk; }
    tresult PLUGIN_API process(ProcessData &data) override {
        const int32 n = data.numSamples;
        if (n < 0 || data.symbolicSampleSize != kSample32) return kInvalidArgument;
        if (n) {
            if (data.numInputs != 1 || data.numOutputs != 1 || !data.inputs || !data.outputs ||
                data.inputs->numChannels != 2 || data.outputs->numChannels != 2 ||
                !data.inputs->channelBuffers32 || !data.outputs->channelBuffers32) return kInvalidArgument;
            for (int c = 0; c < 2; ++c)
                if (!data.inputs->channelBuffers32[c] || !data.outputs->channelBuffers32[c])
                    return kInvalidArgument;
            data.outputs->silenceFlags = data.inputs->silenceFlags;
        }
        int32 cursor = 0;
        double g = gain.load(std::memory_order_relaxed);
        auto render = [&](int32 end) {
            for (; cursor < end; ++cursor)
                for (int c = 0; c < 2; ++c)
                    data.outputs->channelBuffers32[c][cursor] = data.inputs->channelBuffers32[c][cursor] * float(g);
        };
        // Piecewise constant automation, including zero-sample parameter flush.
        auto changes = data.inputParameterChanges;
        for (int32 q = 0; changes && q < changes->getParameterCount(); ++q) {
            auto queue = changes->getParameterData(q);
            if (!queue || queue->getParameterId() != gainId) continue;
            for (int32 j = 0; j < queue->getPointCount(); ++j) {
                int32 pos;
                double next;
                if (queue->getPoint(j, pos, next) != kResultOk || pos < cursor ||
                    (n ? pos >= n : pos != 0) || !valid(next)) continue;
                render(pos);
                g = next;
                gain.store(g, std::memory_order_relaxed);
            }
        }
        render(n);
        return kResultOk;
    }

    int32 PLUGIN_API getParameterCount() override { return 1; }
    tresult PLUGIN_API getParameterInfo(int32 i, ParameterInfo &info) override {
        if (i) return kInvalidArgument;
        info = {};
        info.id = gainId;
        text(info.title, "Gain");
        text(info.shortTitle, "Gain");
        info.defaultNormalizedValue = 1.;
        info.flags = ParameterInfo::kCanAutomate;
        return kResultOk;
    }
    tresult PLUGIN_API getParamStringByValue(ParamID id, ParamValue v, String128 out) override {
        if (id != gainId || !out || !valid(v)) return kInvalidArgument;
        int m = int(v * 1000 + .5);
        out[0] = '0' + m / 1000;
        out[1] = '.';
        for (int i = 4; i >= 2; --i) { out[i] = '0' + m % 10; m /= 10; }
        out[5] = 0;
        return kResultOk;
    }
    tresult PLUGIN_API getParamValueByString(ParamID id, TChar *str, ParamValue &out) override {
        if (id != gainId || !str || (*str != '0' && *str != '1')) return kInvalidArgument;
        uint32 numer = *str++ - '0', denom = 1;
        if (*str == '.') {
            ++str;
            if (*str < '0' || *str > '9') return kInvalidArgument;
            for (int i = 0; i < 9 && *str >= '0' && *str <= '9'; ++i) {
                numer = 10 * numer + (*str++ - '0');
                denom *= 10;
            }
        }
        if (*str || numer > denom) return kInvalidArgument;
        out = double(numer) / denom;
        return kResultOk;
    }
    ParamValue PLUGIN_API normalizedParamToPlain(ParamID, ParamValue v) override { return v; }
    ParamValue PLUGIN_API plainParamToNormalized(ParamID, ParamValue v) override { return v; }
    ParamValue PLUGIN_API getParamNormalized(ParamID id) override { return id == gainId ? gain.load() : 0.; }
    tresult PLUGIN_API setParamNormalized(ParamID, ParamValue) override;
    tresult PLUGIN_API setComponentHandler(IComponentHandler *p) override {
        assign(handler, p);
        return kResultOk;
    }
    IPlugView *PLUGIN_API createView(FIDString name) override;
};

struct View final : Object<View, IPlugView, IPlugViewContentScaleSupport> {
    Plugin *owner;
    IPlugFrame *frame = nullptr;
    ViewRect rect{0, 0, WIDTH, HEIGHT};
    Pointer mouse{NONE, 0, 0, 0};
    bool enlarged = false, refused = false;
    float scale = 1.f;
    explicit View(Plugin *p) : owner(p) { owner->addRef(); owner->view = this; }
    ~View() {
        removed();
        owner->view = nullptr;
        setFrame(nullptr);
        owner->release();
    }
    tresult PLUGIN_API queryInterface(const TUID id, void **out) override {
        if (same(id, FUnknown_iid) || same(id, IPlugView_iid)) return answer(out, static_cast<IPlugView *>(this));
        if (same(id, IPlugViewContentScaleSupport_iid))
            return answer(out, static_cast<IPlugViewContentScaleSupport *>(this));
        return answer(out, nullptr);
    }
    tresult PLUGIN_API isPlatformTypeSupported(FIDString type) override {
        return type && !std::strcmp(type, kPlatformTypeHWND) ? kResultOk : kResultFalse;
    }
    tresult PLUGIN_API attached(void *, FIDString) override;
    tresult PLUGIN_API removed() override;
    tresult PLUGIN_API onWheel(float) override { return kResultFalse; }
    tresult PLUGIN_API onKeyDown(char16, int16, int16) override { return kResultFalse; }
    tresult PLUGIN_API onKeyUp(char16, int16, int16) override { return kResultFalse; }
    tresult PLUGIN_API onFocus(TBool) override { return kResultOk; }
    tresult PLUGIN_API getSize(ViewRect *out) override {
        if (!out) return kInvalidArgument;
        *out = rect;
        return kResultOk;
    }
    tresult PLUGIN_API setFrame(IPlugFrame *p) override { assign(frame, p); return kResultOk; }
    tresult PLUGIN_API canResize() override { return kResultTrue; }
    tresult PLUGIN_API checkSizeConstraint(ViewRect *r) override {
        if (!r) return kInvalidArgument;
        int64 w = int64(r->right) - r->left, h = int64(r->bottom) - r->top;
        return w >= 270 && w <= 1620 && h >= 162 && h <= 972 ? kResultTrue : kResultFalse;
    }
    tresult PLUGIN_API onSize(ViewRect *r) override {
        if (checkSizeConstraint(r) != kResultTrue) return kResultFalse;
        // Preserve the last click when GTK sends a configure event on a move.
        if (rect.right == r->getWidth() && rect.bottom == r->getHeight()) return kResultOk;
        rect = ViewRect(0, 0, r->getWidth(), r->getHeight());
        mouse = {NONE, 0, 0, 0};
        sizeWindow();
        return kResultOk;
    }
    bool resize(float factor, bool large) {
        ViewRect next(0, 0, int((large ? LARGE_W : WIDTH) * factor + .5f),
                      int((large ? LARGE_H : HEIGHT) * factor + .5f));
        if (next.right == rect.right && next.bottom == rect.bottom) return true;
        if (frame) {
            if (frame->resizeView(this, &next) != kResultOk) return false;
            // Hosts may have called onSize synchronously.
            if (next.right == rect.right && next.bottom == rect.bottom) return true;
        } else if (window) return false;
        return onSize(&next) == kResultOk;
    }
    tresult PLUGIN_API setContentScaleFactor(float value) override {
        if (!(value >= .75f && value <= 3.f) || !resize(value, enlarged)) return kResultFalse;
        scale = value;
        return kResultOk;
    }
    void activate(int id) {
        if (id == RESIZE) {
            refused = !resize(scale, !enlarged);
            if (!refused) enlarged = !enlarged;
        } else if (id >= QUARTER && id <= UNITY) {
            auto h = owner->handler;
            double value = (id + 1) * .25;
            if (h) { h->addRef(); h->beginEdit(gainId); }
            owner->setParamNormalized(gainId, value);
            if (h) {
                h->performEdit(gainId, value);
                h->endEdit(gainId);
                h->release();
            }
        }
    }
#ifdef _WIN32
    HWND window = nullptr;
    ATOM klass = 0;
    void sizeWindow();
    void redraw();
    static LRESULT CALLBACK proc(HWND, UINT, WPARAM, LPARAM);
#else
    void *window = nullptr;
    void sizeWindow() {}
    void redraw() {}
#endif
};

tresult PLUGIN_API Plugin::setParamNormalized(ParamID id, ParamValue value) {
    if (id != gainId || !valid(value)) return kInvalidArgument;
    gain.store(value);
    if (view) view->redraw();
    return kResultOk;
}
IPlugView *PLUGIN_API Plugin::createView(FIDString name) {
    return !view && name && !std::strcmp(name, ViewType::kEditor) ? make<View>(this) : nullptr;
}

#ifdef _WIN32
#include "window.h"
#else
tresult PLUGIN_API View::attached(void *, FIDString) { return kNotImplemented; }
tresult PLUGIN_API View::removed() { return kResultOk; }
#endif

struct Factory final : Object<Factory, IPluginFactory2> {
    tresult PLUGIN_API queryInterface(const TUID id, void **out) override {
        return answer(out, same(id, FUnknown_iid) || same(id, IPluginFactory_iid) ||
                      same(id, IPluginFactory2_iid) ? static_cast<IPluginFactory2 *>(this) : nullptr);
    }
    tresult PLUGIN_API getFactoryInfo(PFactoryInfo *p) override {
        if (!p) return kInvalidArgument;
        *p = PFactoryInfo("DAW Lab", "", "", 0);
        return kResultOk;
    }
    int32 PLUGIN_API countClasses() override { return 1; }
    tresult PLUGIN_API getClassInfo(int32 i, PClassInfo *p) override {
        if (!p || i) return kInvalidArgument;
        *p = PClassInfo(cid, PClassInfo::kManyInstances, kVstAudioEffectClass, "Lab Click Probe 3");
        return kResultOk;
    }
    tresult PLUGIN_API getClassInfo2(int32 i, PClassInfo2 *p) override {
        if (!p || i) return kInvalidArgument;
        *p = PClassInfo2(cid, PClassInfo::kManyInstances, kVstAudioEffectClass, "Lab Click Probe 3",
                         0, "Fx|Tools", "DAW Lab", "1.0.0", kVstVersionString);
        return kResultOk;
    }
    tresult PLUGIN_API createInstance(FIDString cls, FIDString id, void **out) override {
        if (!out) return kInvalidArgument;
        *out = nullptr;
        if (!same(cls, cid)) return kNoInterface;
        auto p = make<Plugin>();
        if (!p) return kOutOfMemory;
        auto result = p->queryInterface(id, out);
        p->release();
        return result;
    }
};
}
EXPORT bool PLUGIN_API InitDll() { return true; }
EXPORT bool PLUGIN_API ExitDll() { return true; }
EXPORT Steinberg::IPluginFactory *PLUGIN_API GetPluginFactory() { return Click::make<Click::Factory>(); }
