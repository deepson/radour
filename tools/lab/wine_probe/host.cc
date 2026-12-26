// SPDX-License-Identifier: GPL-3.0-or-later
// Probe the calling Linux thread. No device, priority change or Wine API.
#include "ardour/vestige/vestige.h"
#include <openssl/evp.h>
#include <algorithm>
#include <array>
#include <cerrno>
#include <charconv>
#include <cmath>
#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <dlfcn.h>
#include <filesystem>
#include <iostream>
#include <memory>
#include <sched.h>
#include <stdexcept>
#include <string>
#include <sys/resource.h>
#include <time.h>
#include <vector>

namespace {
using Tick = int64_t;
using Buffer = std::vector<float>;
using Entry = AEffect *(*)(audioMasterCallback);
constexpr Tick ns = 1000000000;
constexpr int banks = 17;
int rate, block;
thread_local bool processing = false;

void check(bool ok, const char *why) {
    if (!ok) throw std::runtime_error(why);
}

int number(const char *text, int low, int high) {
    int value = 0;
    auto end = text + std::strlen(text);
    auto result = std::from_chars(text, end, value);
    check(result.ptr == end && result.ec == std::errc{} && value >= low && value <= high, "argument range");
    return value;
}

Tick now(clockid_t which = CLOCK_MONOTONIC) {
    timespec t{};
    check(clock_gettime(which, &t) == 0, "clock_gettime");
    return t.tv_sec * ns + t.tv_nsec;
}

struct Scheduling {
    int policy, priority, nice, cpus;
    Scheduling() {
        sched_param param{};
        cpu_set_t set;
        policy = sched_getscheduler(0);
        check(policy >= 0 && !sched_getparam(0, &param) && !sched_getaffinity(0, sizeof set, &set),
              "scheduler unavailable");
        priority = param.sched_priority;
        cpus = CPU_COUNT(&set);
        errno = 0;
        nice = getpriority(PRIO_PROCESS, 0);
        check(!errno, "getpriority");
    }

    void print() const {
        const int base = policy & ~SCHED_RESET_ON_FORK;
        const char *name = base == SCHED_OTHER ? "OTHER" : base == SCHED_RR ? "RR" :
            base == SCHED_FIFO ? "FIFO" : base == SCHED_BATCH ? "BATCH" :
            base == SCHED_IDLE ? "IDLE" : base == SCHED_DEADLINE ? "DEADLINE" : "unknown";
        std::cout << "{\"policy\":\"" << name << "\",\"raw_policy\":" << policy <<
            ",\"priority\":" << priority << ",\"nice\":" << nice << ",\"allowed_cpus\":" << cpus << "}";
    }
};

intptr_t callback(AEffect *, int opcode, int, intptr_t, void *ptr, float) {
    switch (opcode) {
    case audioMasterVersion: return 2400;
    case audioMasterGetSampleRate: return rate;
    case audioMasterGetBlockSize: return block;
    case audioMasterGetCurrentProcessLevel: return processing ? 2 : 1;
    case audioMasterWillReplaceOrAccumulate: return 1;
    case audioMasterGetVendorString:
    case audioMasterGetProductString:
        if (!ptr) return 0;
        std::memcpy(ptr, "DAW Lab", 8);
        return 1;
    case audioMasterGetVendorVersion: return 1;
    default: return 0;
    }
}

struct Instance {
    AEffect *fx;
    explicit Instance(Entry entry) : fx(entry(callback)) {
        check(fx && fx->magic == kEffectMagic && fx->dispatcher && fx->setParameter &&
              fx->getParameter && fx->processReplacing && fx->uniqueID == CCONST('L','G','p','1'),
              "unexpected VST identity");
        call(effOpen);
        check(fx->numInputs == 2 && fx->numOutputs == 2 && fx->numParams == 1 &&
              !(fx->flags & effFlagsHasEditor) && (fx->flags & effFlagsCanReplacing),
              "unsupported plugin layout");
        char label[64]{};
        fx->dispatcher(fx, effGetParamName, 0, 0, label, 0);
        check(std::memcmp(label, "Gain", 5) == 0 && call(effCanBeAutomated), "missing Gain");
        call(effSetSampleRate, 0, float(rate));
        call(effSetBlockSize, block);
        call(effMainsChanged, 1);
        call(effStartProcess);
    }

    Instance(const Instance &) = delete;
    ~Instance() {
        call(effStopProcess);
        call(effMainsChanged, 0);
        call(effClose);
    }

    intptr_t call(int op, intptr_t value = 0, float option = 0) {
        return fx->dispatcher(fx, op, 0, value, nullptr, option);
    }

    float gain() const { return fx->getParameter(fx, 0); }
    void set(float value) { fx->setParameter(fx, 0, value); }

    void render(Buffer &in, Buffer &out) {
        float *a[] = {in.data(), in.data() + block};
        float *b[] = {out.data(), out.data() + block};
        fx->processReplacing(fx, a, b, block);
    }
};

using Chain = std::vector<std::unique_ptr<Instance>>;

void identity(Instance &fx) {
    check(fx.gain() == 1.0f, "default Gain");
    constexpr uint32_t words[] = {0, 0x80000000, 1, 0x807fffff, 0x7fc07824,
                                  0x3e800000, 0xbf800000, 0x7f800000};
    Buffer source(2 * block), output(2 * block);
    for (size_t i = 0; i < source.size(); ++i) std::memcpy(&source[i], &words[i % 8], sizeof(float));
    const auto original = source;
    fx.render(source, output);
    check(!std::memcmp(output.data(), original.data(), output.size() * sizeof(float)), "unity bit mismatch");
    fx.render(source, source);
    check(!std::memcmp(source.data(), original.data(), source.size() * sizeof(float)), "in-place unity mismatch");
    for (float value : {0.0f, 0.125f, 0.5f, 0.75f, 1.0f}) {
        for (int i = 0; i < block; ++i) {
            source[i] = (i & 1) ? 0.125f : -0.5f;
            source[i + block] = (i & 1) ? -0.75f : 0.25f;
        }
        fx.set(value);
        check(fx.gain() == value, "Gain readback");
        fx.render(source, output);
        for (size_t i = 0; i < output.size(); ++i)
            check(output[i] == source[i] * value, "stereo or gain mismatch");
        fx.render(source, source);
        check(source == output, "in-place multiplication mismatch");
    }
}

std::string sha(const std::vector<Buffer> &blocks, int cycles) {
    auto ctx = std::unique_ptr<EVP_MD_CTX, decltype(&EVP_MD_CTX_free)>(EVP_MD_CTX_new(), EVP_MD_CTX_free);
    check(ctx && EVP_DigestInit_ex(ctx.get(), EVP_sha256(), nullptr), "SHA init");
    for (int i = 0; i < cycles; ++i) {
        const auto &b = blocks[i % blocks.size()];
        check(EVP_DigestUpdate(ctx.get(), b.data(), b.size() * sizeof(float)), "SHA update");
    }
    unsigned char hash[32];
    unsigned size;
    check(EVP_DigestFinal_ex(ctx.get(), hash, &size) && size == 32, "SHA final");
    std::string hex;
    for (unsigned char c : hash) {
        hex += "0123456789abcdef"[c >> 4];
        hex += "0123456789abcdef"[c & 15];
    }
    return hex;
}

struct Sample { Tick wake, process, finish; };

void metrics(const char *name, const std::vector<Sample> &log, Tick Sample::*field, bool histogram = false) {
    std::vector<Tick> times;
    for (const Sample &cycle : log) times.push_back(cycle.*field);
    std::sort(times.begin(), times.end());
    auto q = [&](int p) { return times[(times.size() * p + 999) / 1000 - 1]; };
    std::cout << ",\"" << name << "\":{\"p50\":" << q(500) << ",\"p95\":" << q(950)
              << ",\"p99\":" << q(990) << ",\"p999\":" << q(999) << ",\"max\":" << times.back() << "}";
    if (!histogram) return;
    std::cout << ",\"finish_ns\":[";
    for (size_t i = 0, j; i < times.size(); i = j) {
        j = i + 1;
        while (j < times.size() && times[j] == times[i]) ++j;
        std::cout << (i ? ",[" : "[") << times[i] << "," << j-i << "]";
    }
    std::cout << "]";
}

void run(Entry entry, int instances, int cycles, const char *backend) {
    Chain chain;
    Buffer state;
    for (int i = 0; i < instances; ++i) {
        chain.push_back(std::make_unique<Instance>(entry));
        identity(*chain.back());
        state.push_back(i % 2 ? 1.0f : 0.5f);
        chain.back()->set(state.back());
    }
    for (int i = 0; i < instances; ++i) check(chain[i]->gain() == state[i], "shared Gain leaked");
    chain.clear();
    Buffer restored;
    for (int i = 0; i < instances; ++i) {
        chain.push_back(std::make_unique<Instance>(entry));
        check(chain.back()->gain() == 1.0f, "stale instance state");
        chain.back()->set(state[i]);
        restored.push_back(chain.back()->gain());
    }
    check(state == restored, "parameter restore mismatch");
    std::vector<Buffer> source(banks, Buffer(2 * block)), expected = source;
    for (int bank = 0; bank < banks; ++bank) {
        for (int i = 0; i < block * 2; ++i) {
            float x = float((i * 73 + bank * 59 + (i >= block ? 31 : 0)) % 1023 - 511) / 512.0f;
            source[bank][i] = x;
            expected[bank][i] = std::ldexp(x, -((instances + 1) / 2));
        }
    }
    Buffer a(2 * block), b(2 * block);
    auto process = [&](int bank) {
        processing = true;
        Buffer *input = &source[bank];
        for (int i = 0; i < instances; ++i) {
            Buffer &output = i % 2 ? b : a;
            chain[i]->render(*input, output);
            input = &output;
        }
        processing = false;
        return input;
    };
    auto verify = [&](Buffer *data, int bank) {
        check(!std::memcmp(data->data(), expected[bank].data(), data->size() * sizeof(float)),
              "chain PCM mismatch");
    };
    for (int i = 0; i < 32; ++i) verify(process(i % banks), i % banks);
    std::vector<Sample> log(cycles);
    const Scheduling before;
    const Tick budget = Tick(block) * ns;
    const Tick cpu_start = now(CLOCK_THREAD_CPUTIME_ID);
    const Tick epoch = now() + 2000000;
    int late = 0;
    for (int i = 0; i < cycles; ++i) {
        // Absolute time, no per-block rounding drift and no lost late observations.
        const Tick release = epoch + Tick(i) * budget / rate;
        const timespec when {release / ns, release % ns};
        int rc;
        do { rc = clock_nanosleep(CLOCK_MONOTONIC, TIMER_ABSTIME, &when, nullptr); } while (rc == EINTR);
        check(rc == 0, "clock_nanosleep");
        const int bank = i % banks;
        const Tick start = now();
        Buffer *output = process(bank);
        const Tick end = now();
        log[i] = {start - release, end - start, end - release};
        late += (end - release) > budget / rate;
        verify(output, bank);  // After end, before the next release.
    }
    const Tick cpu_ns = now(CLOCK_THREAD_CPUTIME_ID) - cpu_start;
    const Scheduling after;
    // All blocks were verified byte-for-byte. Hash the identical sequence
    // afterwards so neither hashing nor histogram construction runs on deadline.
    std::cout << "{\"schema\":1,\"backend\":\"" << backend << "\",\"sample_rate\":" << rate
              << ",\"block_size\":" << block << ",\"instances\":" << instances
              << ",\"cycles\":" << cycles << ",\"deadline_misses\":" << late
              << ",\"budget_floor_ns\":" << budget / rate << ",\"caller_cpu_ns\":" << cpu_ns
              << ",\"dropped\":0,\"xruns\":null,\"gui\":false,\"scheduler_before\":";
    before.print();
    std::cout << ",\"scheduler_after\":";
    after.print();
    metrics("wake", log, &Sample::wake);
    metrics("processing", log, &Sample::process);
    metrics("finish", log, &Sample::finish, true);
    std::cout << ",\"pcm_sha256\":\"" << sha(expected, cycles)
              << "\",\"state_sha256\":\"" << sha({state}, 1)
              << "\",\"restored_sha256\":\"" << sha({restored}, 1) << "\"}\n";
}
} // namespace

int main(int argc, char **argv) {
    try {
        check(argc == 5, "usage: host RATE BLOCK INSTANCES CYCLES");
        rate = number(argv[1], 8000, 192000);
        block = number(argv[2], 8, 8192);
        int instances = number(argv[3], 1, 16);
        int cycles = number(argv[4], 1, 1000000);
#ifdef LAB_PROBE_BRIDGE
        // Explicit future target only. The outer bwrap driver must ensure isolation.
        auto fixed = [](const char *key, const char *expected) {
            const char *value = std::getenv(key);
            return value && std::strcmp(value, expected) == 0;
        };
        check(fixed("HOME", "/profile") && fixed("WINEPREFIX", "/profile/wine") &&
              fixed("LAB_PROBE", "sandbox") && std::filesystem::current_path() == "/probe",
              "requires dedicated /probe sandbox");
        const std::filesystem::path plugin = "/probe/wrappers/Gain.so";
        const char *backend = "yabridge";
#else
        auto plugin = std::filesystem::read_symlink("/proc/self/exe").parent_path() / "ProbeNative.so";
        const char *backend = "native-fixture";
#endif
        void *module = dlopen(plugin.c_str(), RTLD_NOW | RTLD_LOCAL);
        check(module, "cannot load fixed fixture");
        auto entry = reinterpret_cast<Entry>(dlsym(module, "VSTPluginMain"));
        check(entry, "no VSTPluginMain");
        run(entry, instances, cycles, backend);
        check(dlclose(module) == 0, "dlclose");
        return 0;
    } catch (const std::exception &error) {
        std::cerr << "wine_probe: " << error.what() << '\n';
        return 1;
    }
}
