// SPDX-License-Identifier: GPL-3.0-or-later
// Diagnostic build only. One writer (the Winelib VST2 audio thread), one
// observer (the main context dispatching effClose). No process-wide state.
#pragma once

#include <atomic>
#include <cerrno>
#include <cstdio>
#include <sched.h>
#include <unistd.h>

namespace lab_vst2 {
using Count = unsigned long long;
using Counter = std::atomic<Count>;
static_assert(Counter::is_always_lock_free);

struct Policy {
    int policy, priority, error;
    bool operator==(const Policy&) const = default;
};

inline Policy current() noexcept {
    const int policy = sched_getscheduler(0);
    if (policy < 0) return {-1, -1, errno};
    sched_param param{};
    if (sched_getparam(0, &param)) return {policy, -1, errno};
    return {policy, param.sched_priority, 0};
}

struct Outcome {
    int requested;
    bool success;
    int error;
    Policy before, after;
    bool operator==(const Outcome&) const = default;
};

// Publication is one-way. Only the producer writes a key, once, before
// publishing its first count. Never reuse a slot or wrap a count to zero.
struct Slot {
    Outcome key{};
    Counter count{0};
};

inline void increment(Counter& counter) noexcept {
    const auto n = counter.load(std::memory_order_relaxed);
    if (n != ~Count{0}) counter.store(n + 1, std::memory_order_release);
}

template<unsigned Capacity>
struct Attempts {
    Slot slots[Capacity];
    Counter extra_ok{0}, extra_failed{0};

    template<class Set, class Get = decltype(&current)>
    void attempt(int priority, Set set, Get get = current) noexcept {
        const int incoming = errno;
        const Policy before = get();
        errno = incoming;
        const bool ok = set(true, priority); // original helper, exactly once
        const int saved = errno;
        const Outcome key{priority, ok, ok ? 0 : saved, before, get()};
        errno = saved;
        for (auto& slot : slots) {
            if (!slot.count.load(std::memory_order_relaxed)) {
                slot.key = key;
            } else if (!(slot.key == key)) {
                continue;
            }
            increment(slot.count);
            return;
        }
        increment(ok ? extra_ok : extra_failed);
    }
};

// Only used outside the audio loop. One bounded line also works with the
// upstream stderr forwarder. Do not retry a blocked or interrupted sink.
struct Report {
    char text[4000];
    unsigned used = 0;

    template<class... Args>
    void append(const char* fmt, Args... args) noexcept {
        if (used >= sizeof(text)) return;
        int n = std::snprintf(text + used, sizeof(text) - used, fmt, args...);
        if (n < 0 || static_cast<unsigned>(n) >= sizeof(text) - used)
            used = sizeof(text);
        else
            used += static_cast<unsigned>(n);
    }

    template<unsigned N>
    void group(const char* source, const Attempts<N>& data) noexcept {
        append(",\"%s\":{\"outcomes\":[", source);
        Count success = 0, failures = 0;
        for (const auto& slot : data.slots) {
            const auto count = slot.count.load(std::memory_order_acquire);
            if (!count) break;
            const auto& k = slot.key;
            append("%s{\"count\":%llu,\"requested\":%d,\"success\":%s,\"errno\":%d,"
                   "\"before\":[%d,%d,%d],\"after\":[%d,%d,%d]}",
                   success || failures ? "," : "", count, k.requested, k.success ? "true" : "false",
                   k.error, k.before.policy, k.before.priority, k.before.error,
                   k.after.policy, k.after.priority, k.after.error);
            (k.success ? success : failures) += count;
        }
        const Count extra_ok = data.extra_ok.load(std::memory_order_acquire);
        const Count extra_failed = data.extra_failed.load(std::memory_order_acquire);
        append("],\"attempts\":%llu,\"failures\":%llu,\"overflow\":%llu}",
               success + failures + extra_ok + extra_failed, failures + extra_failed,
               extra_ok + extra_failed);
    }
};

struct Priority {
    Attempts<1> startup;
    Attempts<8> sync;
    Counter blocks{0};

    void report() const noexcept {
        const int saved = errno;
        Report out;
        out.append("LAB_VST2_RT {\"schema\":1,\"role\":\"winelib_vst2_audio\","
                   "\"blocks\":%llu", blocks.load(std::memory_order_acquire));
        out.group("startup", startup);
        out.group("sync", sync);
        out.append("}\n");
        if (out.used < sizeof(out.text)) {
            const auto result = ::write(STDERR_FILENO, out.text, out.used);
            (void)result;
        }
        errno = saved;
    }
};
} // namespace lab_vst2
