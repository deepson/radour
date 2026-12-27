// SPDX-License-Identifier: GPL-3.0-or-later
// HOST-15. JACK is the *only* clock. Keep all checking except bounded
// sample comparisons, timing and counters outside the process callback.
#include "ardour/vestige/vestige.h"
#include <jack/jack.h>
#include <openssl/evp.h>
#include <nlohmann/json.hpp>
#include <algorithm>
#include <array>
#include <atomic>
#include <chrono>
#include <cmath>
#include <cstring>
#include <dlfcn.h>
#include <filesystem>
#include <future>
#include <iostream>
#include <memory>
#include <sched.h>
#include <thread>
#include <unistd.h>
#include <X11/Xlib.h>
#include <X11/Xutil.h>

namespace {
using Json = nlohmann::json;
using Tick = int64_t;
using Buffer = std::vector<float>;
using Entry = AEffect* (*)(audioMasterCallback);
constexpr int rate = 48000, slots = 4, banks = 17;
constexpr std::array<float, slots> levels{.5f, 1.f, .25f, .96875f};
int block;
bool native;
bool record_flag;
thread_local VstTimeInfo transport{};

void check(bool ok, const char* message) {
    if (!ok) throw std::runtime_error(message);
}

intptr_t callback(AEffect*, int op, int, intptr_t, void*, float) {
    switch (op) {
        case audioMasterVersion: return 2400;
        case audioMasterGetSampleRate: return rate;
        case audioMasterGetBlockSize: return block;
        case audioMasterGetTime:
            transport.sampleRate = rate;
            transport.flags = kVstTransportPlaying | (record_flag ? kVstTransportRecording : 0);
            return reinterpret_cast<intptr_t>(&transport);
        case audioMasterGetCurrentProcessLevel: return 2;
        case audioMasterWillReplaceOrAccumulate: return 1;
        default: return 0;
    }
}

float coefficient(int slot) {
    return slot % 2 ? levels[slot] * levels[slot] : levels[slot];
}

struct Instance {
    AEffect* fx;
    Instance(Entry entry, int slot) : fx(entry(callback)) {
        const int id = native ? CCONST('L','G','p','1') :
                       slot % 2 ? CCONST('L','T','r','2') : CCONST('L','C','k','1');
        check(fx && fx->magic == kEffectMagic && fx->uniqueID == id &&
              fx->processReplacing && fx->dispatcher && fx->setParameter && fx->getParameter,
              "wrong fixture");
        call(effOpen);
        check(fx->numInputs == 2 && fx->numOutputs == 2 && fx->numParams == 1 &&
              bool(fx->flags & effFlagsHasEditor) == !native, "wrong layout");
        call(effSetSampleRate, 0, rate);
        call(effSetBlockSize, block);
        call(effMainsChanged, 1);
        call(effStartProcess);
        check(gain() == 1.f, "instance leaked");
    }
    void call(int op, intptr_t value = 0, float option = 0) {
        fx->dispatcher(fx, op, 0, value, nullptr, option);
    }
    float gain() { return fx->getParameter(fx, 0); }
    ~Instance() {
        call(effStopProcess);
        call(effMainsChanged, 0);
        call(effClose);
    }
};
using Chain = std::vector<std::unique_ptr<Instance>>;
#include "../wine_probe/gui_group.h"

std::string hash(const std::vector<Buffer>& pcm, int count) {
    std::unique_ptr<EVP_MD_CTX, decltype(&EVP_MD_CTX_free)> ctx(EVP_MD_CTX_new(), EVP_MD_CTX_free);
    check(ctx && EVP_DigestInit_ex(ctx.get(), EVP_sha256(), nullptr), "hash init");
    for (int i = 0; i < count; ++i) {
        auto& b = pcm[i % pcm.size()];
        check(EVP_DigestUpdate(ctx.get(), b.data(), b.size()*sizeof(float)), "hash update");
    }
    unsigned char bytes[32];
    unsigned size;
    check(EVP_DigestFinal_ex(ctx.get(), bytes, &size) && size == 32, "hash");
    std::string hex;
    for (auto c : bytes) {
        hex += "0123456789abcdef"[c >> 4];
        hex += "0123456789abcdef"[c & 15];
    }
    return hex;
}

Tick now() {
    timespec t{};
    clock_gettime(CLOCK_MONOTONIC, &t);
    return Tick(t.tv_sec)*1000000000 + t.tv_nsec;
}

struct Scheduling {
    int policy = -1;
    sched_param param{};
    void read() {
        policy = sched_getscheduler(0);
        if (sched_getparam(0, &param)) policy = -1;
    }
    Json json() const {
        check(policy >= 0, "missing thread policy");
        return {{"policy", policy & ~SCHED_RESET_ON_FORK}, {"priority", param.sched_priority}};
    }
};

struct Trial {
    Chain& chain;
    jack_client_t* client;
    jack_port_t* output;
    std::vector<Buffer> source, reference;
    Buffer a, b;
    std::vector<Tick> processing, finish;
    Scheduling before, after;
    int warmup = (rate + block - 1) / block, current = -warmup;
    std::atomic<int> xruns{0};
    std::atomic<bool> done{false};
    int misses = 0, xruns_before = 0, measured_xruns = 0;
    bool clock_available = true;
    int bad_quantum = -1, mismatch_count = 0, first_bad = 0, last_bad = 0;
    int bad_warmup = 0, first_index = -1;
    Tick first_bad_time = 0;
    float actual = 0, expected = 0;
    std::array<uint64_t, slots> first_copies{}, initial_copies{};
    std::array<int, slots> missing{};
    Tick first = 0, last = 0;
    int latency = -1;
    using Counter = uint64_t (*)(AEffect*);
    Counter counter = nullptr;
    uint64_t copies = 0;
    using Counts = void (*)(uint64_t*, uint64_t*);
    Counts counts = nullptr;
    uint64_t late = 0, skipped = 0;
    std::array<Tick, slots> last_calls{}, max_call{}, first_bad_calls{};

    uint64_t read_copies() {
        uint64_t sum = 0;
        if (counter) for (auto& item : chain) sum += counter(item->fx);
        return sum;
    }

    Trial(Chain& c, int cycles)
        : chain(c), source(banks, Buffer(2 * block)), reference(source),
          a(2 * block), b(2 * block), processing(cycles), finish(cycles) {
        for (int bank = 0; bank < banks; ++bank) {
            for (int i = 0; i < block * 2; ++i) {
                float x = float((i*73 + bank*59 + (i >= block ? 31 : 0)) % 1023 - 511) / 512.f;
                source[bank][i] = x;
                for (int j = 0; j < slots; ++j) x *= coefficient(j);
                reference[bank][i] = x;
            }
        }
        // Measure sample displacement across the entire chain before warmup.
        Buffer impulse(2 * block);
        impulse[0] = impulse[block] = 1.f;
        auto& response = render(impulse);
        for (int i = 0; i < block; ++i) {
            if (response[i] && response[i] == response[i + block]) { latency = i; break; }
        }
        check(latency == 0, "fixture delayed the impulse");
        if (!native) {
            auto* module = dlopen("/dsp/dawlab-vst2.so", RTLD_NOLOAD | RTLD_NOW);
            check(module, "missing loaded DSP");
            counter = reinterpret_cast<Counter>(dlsym(module, "dawlab_v1_channel_copies"));
            check(counter, "missing copy counter");
            counts = reinterpret_cast<Counts>(dlsym(module, "dawlab_v1_audio_counts"));
            check(counts, "missing audio counters");
            dlclose(module);
        }
    }

    Buffer& render(Buffer& input) {
        Buffer* from = &input;
        auto start = now();
        for (int i = 0; i < slots; ++i) {
            auto* fx = chain[i]->fx;
            auto* to = i % 2 ? &b : &a;
            float* in[] = {from->data(), from->data() + block};
            float* out[] = {to->data(), to->data() + block};
            fx->processReplacing(fx, in, out, block);
            const auto stop = now();
            last_calls[i] = stop - start;
            if (current >= 0) max_call[i] = std::max(max_call[i], last_calls[i]);
            start = stop;
            from = to;
        }
        return *from;
    }

    int cycle(jack_nframes_t n) noexcept {
        float* port = static_cast<float*>(jack_port_get_buffer(output, n));
        if (done.load() || int(n) != block) {
            std::fill_n(port, n, 0.f);
            if (!done.load()) { bad_quantum = int(n); done = true; }
            return 0;
        }
        if (current == -1) before.read();
        if (current == 0) {
            xruns_before = xruns.load();
            copies = read_copies();
            if (counts) counts(&late, &skipped);
            if (counter) for (int i = 0; i < slots; ++i)
                initial_copies[i] = counter(chain[i]->fx);
        }
        const int bank = (current + banks * warmup) % banks;
        jack_nframes_t frame;
        jack_time_t start_us, next_us;
        float period;
        const int rc = jack_get_cycle_times(client, &frame, &start_us, &next_us, &period);
        transport.samplePos = double(current + warmup)*block;
        const Tick start = now();
        auto& result = render(source[bank]);
        const Tick end = now();
        const auto ended_us = jack_get_time();
        if (current >= 0) {
            if (!current) first = start;
            last = end;
            processing[current] = end - start;
            if (rc || !start_us || next_us <= start_us || ended_us < start_us) {
                clock_available = false;
            } else {
                finish[current] = Tick(ended_us - start_us)*1000;
                misses += ended_us > next_us;
            }
        }
        std::copy_n(result.data(), block, port);
        if (std::memcmp(result.data(), reference[bank].data(), 2*block*sizeof(float))) {
            if (current < 0) ++bad_warmup;
            if (!mismatch_count++) {
                first_bad = current;
                first_bad_time = end - start;
                first_bad_calls = last_calls;
                for (int i = 0; i < block*2; ++i) {
                    if (std::memcmp(&result[i], &reference[bank][i], sizeof(float))) {
                        first_index = i;
                        actual = result[i];
                        expected = reference[bank][i];
                        break;
                    }
                }
                if (counter) for (int i = 0; i < slots; ++i)
                    first_copies[i] = counter(chain[i]->fx) - initial_copies[i];
            }
            last_bad = current;
        }
        if (++current == int(processing.size())) {
            copies = read_copies() - copies;
            if (counts) {
                uint64_t l, s;
                counts(&l, &s);
                late = l - late;
                skipped = s - skipped;
            }
            measured_xruns = xruns.load() - xruns_before;
            after.read();
            done.store(true);
        }
        return 0;
    }

    void measure() {
        client = jack_client_open("radour-pair", JackNoStartServer, nullptr);
        check(client && jack_get_sample_rate(client) == rate && int(jack_get_buffer_size(client)) == block,
              "wrong virtual JACK rate or quantum");
        output = jack_port_register(client, "probe", JACK_DEFAULT_AUDIO_TYPE, JackPortIsOutput, 0);
        check(output && !jack_set_process_callback(client, [](jack_nframes_t n, void* p) {
            return static_cast<Trial*>(p)->cycle(n);
        }, this) && !jack_set_xrun_callback(client, [](void* p) {
            ++static_cast<Trial*>(p)->xruns;
            return 0;
        }, this), "JACK callbacks");
        check(!jack_activate(client), "JACK activation");
        while (!done.load()) std::this_thread::sleep_for(std::chrono::milliseconds(5));
        check(!jack_deactivate(client) && !jack_client_close(client), "JACK shutdown");
        if (bad_quantum >= 0 || current != int(processing.size())) {
            std::cerr << "PAIR_FAILURE " << Json{{"reason", "changed_quantum"},
                {"expected_block", block}, {"actual_block", bad_quantum}, {"cycle", current}} << '\n';
            check(false, "JACK quantum changed");
        }
        if (mismatch_count || copies != (native ? 0u : uint64_t(current)*slots*4)) {
            if (counter) for (int i = 0; i < slots; ++i)
                missing[i] = current - int((counter(chain[i]->fx) - initial_copies[i]) / 4);
        }
        check(!std::system("/usr/bin/python3 -I -B /probe/observe.py"), "observer");
    }

    Json metrics(std::vector<Tick>& v) {
        std::sort(v.begin(), v.end());
        auto q = [&](int p) { return v[(v.size()*p + 999)/1000 - 1]; };
        return {{"p50", q(500)}, {"p99", q(990)}, {"p999", q(999)}, {"max", v.back()}};
    }

    void report(bool gui) {
        Json row = {{"schema", 3}, {"sample_rate", rate}, {"block_size", block},
                    {"record_flag", record_flag}, {"max_call_ns_by_slot", max_call},
                    {"late_replies", counts ? Json(late) : Json(nullptr)},
                    {"skipped_calls", counts ? Json(skipped) : Json(nullptr)},
                    {"cycles", current}, {"warmup", warmup}, {"elapsed_ns", last - first},
                    {"seconds", double(current)*block/rate}, {"instances", slots}, {"gui", gui},
                    {"levels", levels}, {"shm_channel_copies", copies}, {"xruns", measured_xruns}, {"latency_samples", latency},
                    {"scheduler_before", before.json()}, {"scheduler_after", after.json()},
                    {"processing_ns", metrics(processing)}, {"input_sha256", hash(source, current)},
                    {"pcm_sha256", hash(reference, current)},
                    {"finish_ns", clock_available ? metrics(finish) : Json(nullptr)},
                    {"deadline_misses", clock_available ? Json(misses) : Json(nullptr)}};
        row["valid"] = !mismatch_count && copies == (native ? 0u : uint64_t(current)*slots*4);
        if (!row["valid"].get<bool>()) {
            // Preserve all timing and scheduler evidence even on loss.
            // Never report the reference hash as the actual failed output.
            row["reference_pcm_sha256"] = row["pcm_sha256"];
            row["pcm_sha256"] = nullptr;
            row.update(Json{{"reason", mismatch_count ? "pcm_mismatch" : "missing_copies"},
                {"missing_exchanges_by_slot", missing}, {"mismatches", mismatch_count},
                {"warmup_mismatches", bad_warmup}, {"first_bad_cycle", first_bad},
                {"first_bad_calls_ns", first_bad_calls},
                {"last_bad_cycle", last_bad}, {"first_bad_processing_ns", first_bad_time},
                {"first_bad_sample", first_index}, {"expected", expected}, {"actual", actual},
                {"copies_at_first_mismatch", first_copies}});
        }
        std::cout << row.dump() << std::endl;
    }
};
} // namespace

int main(int argc, char** argv) try {
    check(argc == 4 && std::filesystem::current_path() == "/probe" &&
          std::getenv("LAB_PROBE") && std::string(std::getenv("LAB_PROBE")) == "sandbox" &&
          std::getenv("WINEPREFIX") && std::string(std::getenv("WINEPREFIX")) == "/profile/wine",
          "requires private fixture");
    check(XInitThreads(), "XInitThreads");
    block = std::stoi(argv[1]);
    const int cycles = std::stoi(argv[2]);
    check(block >= 64 && block <= 1024 && !(block & (block-1)) && cycles > 0 && cycles <= 1000000, "range");
    record_flag = std::getenv("LAB_RECORD_FLAG") != nullptr;
    native = std::string(argv[3]) == "native";
    std::array<Entry, 2> entries{};
    for (int i = 0; i < 2; ++i) {
        void* lib = dlopen(native ? "/probe/ProbeNative.so" :
                            i ? "/probe/wrappers/Trim.so" : "/probe/wrappers/Click.so", RTLD_NOW | RTLD_LOCAL);
        check(lib, "fixture module");
        entries[i] = reinterpret_cast<Entry>(dlsym(lib, "VSTPluginMain"));
        check(entries[i], "fixture entry");
    }
    Chain chain;
    std::array<Chunk, slots> chunks{};
    for (int round = 0; round < 2; ++round) {
        chain.clear();
        for (int i = 0; i < slots; ++i) {
            chain.emplace_back(std::make_unique<Instance>(entries[i%2], i));
            auto& item = *chain.back();
            if (round && !native) load_chunk(item, chunks[i]);
            else {
                item.fx->setParameter(item.fx, 0, native ? coefficient(i) : levels[i]);
                if (!native) chunks[i] = save_chunk(item);
            }
        }
        for (int i = 0; i < slots; ++i)
            check(chain[i]->gain() == (native ? coefficient(i) : levels[i]), "state leakage");
    }
    Editors editors(chain);
    Trial trial(chain, cycles);
    auto worker = std::async(std::launch::async, [&] { trial.measure(); });
    editors.pump(worker);
    for (int i = 0; i < slots; ++i) {
        check(chain[i]->gain() == (native ? coefficient(i) : levels[i]), "gain drift");
        if (!native) check(save_chunk(*chain[i]) == chunks[i], "state drift");
    }
    trial.report(editors.open);
    return 0;
} catch (const std::exception& e) {
    std::cerr << "paired: " << e.what() << '\n';
    return 1;
}
