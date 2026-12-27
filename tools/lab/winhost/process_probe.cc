// SPDX-License-Identifier: GPL-3.0-or-later
// HOST-RT. One synthetic stereo insert. No JACK clock, GUI or session.
#include "ardour/vestige/vestige.h"
#include "../ui_win_probe/vst3/abi.h"
#include "pluginterfaces/vst/ivsthostapplication.h"
#include "pluginterfaces/vst/ivstprocesscontext.h"
#include <algorithm>
#include <array>
#include <cstdlib>
#include <dlfcn.h>
#include <fstream>
#include <iostream>
#include <nlohmann/json.hpp>
#include <sched.h>
#include <sys/resource.h>
#include <time.h>
#include <vector>
#ifdef COUNT_PROCESS_CALLS
#include "process_counts.h"
#endif
#ifdef PROBE_FAULTS
#include "process_faults.h"
#endif

namespace {
using namespace Click;
using Json = nlohmann::json;
constexpr int rate = 48000, warmup = 512;
int frames;
VstTimeInfo transport{};

void check(bool ok, const char* message) {
    if (!ok) throw std::runtime_error(message);
}

template<class T> T symbol(void* lib, const char* name) {
    auto fn = reinterpret_cast<T>(dlsym(lib, name));
    check(fn != nullptr, name);
    return fn;
}

intptr_t callback(AEffect*, int op, int, intptr_t, void*, float) {
    switch (op) {
        case audioMasterVersion: return 2400;
        case audioMasterGetSampleRate: return rate;
        case audioMasterGetBlockSize: return frames;
        case audioMasterGetTime: return reinterpret_cast<intptr_t>(&transport);
        case audioMasterGetCurrentProcessLevel: return 2;
        case audioMasterWillReplaceOrAccumulate: return 1;
        default: return 0;
    }
}

struct V2 {
    AEffect* fx;
    explicit V2(void* lib) : fx(symbol<AEffect* (*)(audioMasterCallback)>(lib,"VSTPluginMain")(callback)) {
        check(fx && fx->uniqueID == CCONST('L','C','k','1') && fx->processReplacing, "VST2 class");
        auto call = [&](int op, int value = 0, float option = 0) {
            fx->dispatcher(fx, op, 0, value, nullptr, option);
        };
        call(effOpen);
        check(fx->numInputs == 2 && fx->numOutputs == 2 && fx->numParams == 1, "VST2 layout");
        call(effSetSampleRate, 0, rate);
        call(effSetBlockSize, frames);
        call(effMainsChanged, 1);
        call(effStartProcess);
        fx->setParameter(fx, 0, .5f);
        check(fx->getParameter(fx, 0) == .5f, "VST2 gain");
        transport.sampleRate = rate;
        transport.flags = kVstTransportPlaying;
    }
    void process(float** in, float** out, int64_t pos) {
        transport.samplePos = pos;
        fx->processReplacing(fx, in, out, frames);
    }
    ~V2() {
        for (auto op : {effStopProcess, effMainsChanged, effClose})
            fx->dispatcher(fx, op, 0, 0, nullptr, 0);
    }
};

struct Host final : IHostApplication {
    std::atomic<uint32> refs{1};
    uint32 PLUGIN_API addRef() override { return ++refs; }
    uint32 PLUGIN_API release() override { return --refs; }
    tresult PLUGIN_API queryInterface(const TUID id, void** ptr) override {
        *ptr = nullptr;
        if (!same(id,FUnknown_iid) && !same(id,IHostApplication_iid)) return kNoInterface;
        *ptr = static_cast<IHostApplication*>(this);
        addRef();
        return kResultOk;
    }
    tresult PLUGIN_API getName(String128 text) override {
        std::copy_n(u"Radour", 7, text);
        return kResultOk;
    }
    tresult PLUGIN_API createInstance(TUID, TUID, void** ptr) override {
        *ptr = nullptr;
        return kNotImplemented;
    }
};

struct V3 {
    Host host;
    void* lib;
    IPluginFactory* factory;
    IComponent* component;
    IAudioProcessor* processor;
    ProcessContext context{};
    ProcessData data{};
    AudioBusBuffers input{}, output{};
    explicit V3(void* module) : lib(module) {
        check(symbol<bool (*)(void*)>(lib, "ModuleEntry")(lib), "ModuleEntry");
        factory = symbol<IPluginFactory* (*)()>(lib, "GetPluginFactory")();
        PClassInfo info{};
        void* p = nullptr;
        check(factory && factory->countClasses() == 1 && !factory->getClassInfo(0,&info) &&
              same(info.cid,cid) && !factory->createInstance(info.cid,IComponent_iid,&p) && p, "VST3 class");
        component = static_cast<IComponent*>(p);
        check(!component->initialize(&host), "initialize");
        check(!component->queryInterface(IAudioProcessor_iid,&p) && p, "processor");
        processor = static_cast<IAudioProcessor*>(p);
        SpeakerArrangement layout = SpeakerArr::kStereo;
        ProcessSetup setup{kRealtime,kSample32,frames,rate};
        check(!processor->setBusArrangements(&layout,1,&layout,1) && !processor->setupProcessing(setup) &&
              !component->activateBus(kAudio,kInput,0,true) && !component->activateBus(kAudio,kOutput,0,true) &&
              !component->setActive(true) && !processor->setProcessing(true), "VST3 layout");
        check(!component->queryInterface(IEditController_iid,&p) && p, "controller");
        auto* controller = static_cast<IEditController*>(p);
        check(!controller->setParamNormalized(gainId,.5) && controller->getParamNormalized(gainId)==.5,
              "VST3 gain");
        controller->release();
        input.numChannels = output.numChannels = 2;
        data.processMode = kRealtime;
        data.symbolicSampleSize = kSample32;
        data.numSamples = frames;
        data.numInputs = data.numOutputs = 1;
        data.inputs = &input;
        data.outputs = &output;
        data.processContext = &context;
        context.state = ProcessContext::kPlaying;
        context.sampleRate = rate;
    }
    void process(float** in, float** out, int64_t pos) {
        input.channelBuffers32 = in;
        output.channelBuffers32 = out;
        context.projectTimeSamples = pos;
        check(!processor->process(data), "process");
    }
    ~V3() {
        processor->setProcessing(false);
        component->setActive(false);
        processor->release();
        component->terminate();
        component->release();
        factory->release();
        symbol<bool (*)()>(lib,"ModuleExit")();
    }
};

#ifndef COUNT_PROCESS_CALLS
int64_t now(clockid_t clock = CLOCK_MONOTONIC) {
    timespec t{};
    check(!clock_gettime(clock,&t), "clock");
    return int64_t(t.tv_sec)*1000000000+t.tv_nsec;
}
int pss_kib() {
    std::ifstream file("/proc/self/smaps_rollup");
    for (std::string key; file >> key; file.ignore(4096, '\n')) {
        int value;
        if (key == "Pss:" && file >> value) return value;
    }
    throw std::runtime_error("PSS unavailable");
}
#endif

template<class Plugin> Json exercise(Plugin& plugin, int cycles, const std::string& kind) {
    auto path = std::string(std::getenv("DAWLAB_HOST_DIR"))+"/dawlab-"+kind+".so";
    auto lib = dlopen(path.c_str(), RTLD_NOLOAD|RTLD_NOW);
    check(lib, "missing resident client");
    auto failed = symbol<unsigned (*)()>(lib, "dawlab_v1_failed_instances");
    auto counts = symbol<void (*)(uint64_t*,uint64_t*)>(lib, "dawlab_v1_audio_counts");
    using Stereo = std::array<std::array<float,1024>,2>;
    std::array<Stereo,31> signal{}, expected{};
    Stereo output{};
    for (size_t j=0; j<signal.size(); ++j)
        for (int c=0; c<2; ++c)
            for (int i=0; i<frames; ++i) {
                signal[j][c][i] = (int((j*351+i*17+c*1033)%4096)-2048)/2048.f;
                expected[j][c][i] = signal[j][c][i]*.5f;
            }
    float* dest[] = {output[0].data(),output[1].data()};
    sched_param scheduler{};
    const int policy = sched_getscheduler(0);
    check(policy >= 0 && !sched_getparam(0,&scheduler), "caller scheduling");
    Json row{{"format",kind},{"frames",frames},{"blocks",cycles},{"warmup",warmup},
             {"policy",policy},{"priority",scheduler.sched_priority}};
#ifdef COUNT_PROCESS_CALLS
    probe::Counts calls{};
#else
    std::vector<int64_t> elapsed(cycles);
    int64_t cpu = 0;
    rusage before{}, after{};
    int pss = 0;
#endif
    for (int n=0; n<warmup+cycles; ++n) {
        auto& next = signal[n%signal.size()];
        float* src[] = {next[0].data(),next[1].data()};
#ifdef COUNT_PROCESS_CALLS
        if (n == warmup) probe::active = &calls;
#else
        if (n == warmup) {
            pss = pss_kib();
            check(!getrusage(RUSAGE_THREAD,&before), "rusage");
            cpu = now(CLOCK_THREAD_CPUTIME_ID);
        }
        const auto start = now();
#endif
        plugin.process(src, dest, int64_t(n)*frames);
#ifndef COUNT_PROCESS_CALLS
        if (n >= warmup) elapsed[n-warmup] = now()-start;
#endif
        auto& reference = expected[n%signal.size()];
        for (int c=0; c<2; ++c)
            check(!std::memcmp(dest[c],reference[c].data(),frames*sizeof(float)), "PCM mismatch");
    }
#ifdef COUNT_PROCESS_CALLS
    probe::active = nullptr;
    row["calls"] = {{"sendmsg",calls.send},{"recvmsg",calls.receive},{"eagain",calls.again},
                    {"ppoll",calls.poll},{"sched_getparam",calls.priority},
                    {"tx",calls.bytes_out},{"rx",calls.bytes_in}};
#else
    cpu = now(CLOCK_THREAD_CPUTIME_ID)-cpu;
    check(!getrusage(RUSAGE_THREAD,&after), "rusage");
    const int end_pss = pss_kib();
    row["cpu_ns"] = cpu;
    row["pss_kib"] = {pss,end_pss};
    row["switches"] = {after.ru_nvcsw-before.ru_nvcsw,after.ru_nivcsw-before.ru_nivcsw};
    row["faults"] = {after.ru_minflt-before.ru_minflt,after.ru_majflt-before.ru_majflt};
    std::sort(elapsed.begin(), elapsed.end());
    row["ns"] = {elapsed[(cycles-1)/2],elapsed[(cycles*99-1)/100],
                 elapsed[(cycles*999-1)/1000],elapsed.back()};
    row["over_period"] = elapsed.end()-std::upper_bound(elapsed.begin(),elapsed.end(),int64_t(frames)*1000000000/rate);
#endif
    uint64_t late, skipped;
    check(policy == sched_getscheduler(0) && !sched_getparam(0,&scheduler) &&
          row["priority"] == scheduler.sched_priority, "caller scheduling changed");
    counts(&late,&skipped);
    check(!failed() && !skipped, "missing DSP");
    row["late_including_warmup"] = late;
    row["skipped"] = skipped;
    row["checked_samples"] = int64_t(cycles+warmup)*frames*2;
#ifdef PROBE_FAULTS
    row["faults_transient_skips"] = probe::check_faults(plugin,frames,kind,failed,counts);
#endif
    return row;
}
}

int main(int argc, char** argv) try {
    check(argc == 4 && std::getenv("DAWLAB_HOST_DIR") && std::getenv("LAB_PROBE") &&
          std::string(std::getenv("LAB_PROBE")) == "sandbox", "private probe required");
    std::string kind = argv[1];
    frames = std::stoi(argv[2]);
    int cycles = std::stoi(argv[3]);
    check((kind=="vst2" || kind=="vst3") && frames>0 && frames<=1024 &&
          cycles>=1 && cycles<=1000000, "arguments");
    auto module = dlopen(kind == "vst2" ? "/probe/wrappers/ClickProbe.so" :
        "/probe/wrappers/ClickProbe3.vst3/Contents/x86_64-linux/ClickProbe3.so",RTLD_NOW|RTLD_LOCAL);
    check(module, "module");
    Json result;
    if (kind=="vst2") { V2 plugin(module); result = exercise(plugin,cycles,kind); }
    else { V3 plugin(module); result = exercise(plugin,cycles,kind); }
    std::cout << "PROCESS " << result.dump() << std::endl;
    return 0;
} catch (const std::exception& e) {
    std::cerr << "PROCESS ERROR " << e.what() << '\n';
    return 1;
}
