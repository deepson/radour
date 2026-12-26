// SPDX-License-Identifier: GPL-3.0-or-later
#include "vst2_priority.h"
#include <cassert>
#include <thread>
#include <cstring>

using namespace lab_vst2;

// Compile the exact upstream helper, but give it no route to a real setter.
static Policy simulated{SCHED_OTHER, 0, 0};
static int calls, failure;
static bool unchanged;

static int fake_set(pid_t tid, int mode, const sched_param* params) {
    assert(tid == 0 && mode == SCHED_FIFO);
    assert(errno == ENOENT); // the extra query must not leak its errno
    ++calls;
    if (failure) {
        errno = failure;
        return -1;
    }
    if (!unchanged) simulated = {mode, params->sched_priority, 0};
    return 0;
}

#define sched_setscheduler fake_set
#include "setter.inc"
#undef sched_setscheduler

static Policy readback() {
    errno = EIO;
    return simulated;
}

int main() {
    const auto real = current();
    assert(real.policy >= 0 && !real.error);
    Priority probe, idle;
    idle.report();
    auto attempt = [](auto& source, int priority) {
        errno = ENOENT;
        source.attempt(priority, set_realtime_priority, readback);
        assert(errno == (failure ? failure : ENOENT));
    };
    failure = EPERM;
    attempt(probe.startup, 5);
    for (int i = 0; i < 8192; ++i) {
        increment(probe.blocks);
        if (i % 1024 == 0) attempt(probe.sync, 40);
    }
    failure = 0;
    attempt(probe.sync, 60);
    failure = EINVAL;
    attempt(probe.sync, 102);
    failure = 0;
    unchanged = true; // successful syscall alone is insufficient
    attempt(probe.sync, 41);
    simulated = {-1, -1, EACCES};
    attempt(probe.sync, 42);
    assert(calls == 13);
    errno = EPIPE;
    probe.report();
    assert(errno == EPIPE);

    Priority many;
    failure = EPERM;
    for (int n = 1; n <= 12; ++n) {
        increment(many.blocks);
        attempt(many.sync, n);
    }
    failure = 0;
    increment(many.blocks);
    attempt(many.sync, 99);
    many.report();

    // Concurrent reader must never see a partially published outcome.
    Priority concurrent;
    std::atomic<bool> done{false};
    unchanged = false;
    simulated = {SCHED_OTHER, 0, 0};
    std::thread writer([&] {
        for (int i = 0; i < 100000; ++i) {
            increment(concurrent.blocks);
            attempt(concurrent.sync, 8);
        }
        done.store(true, std::memory_order_release);
    });
    do {
        Report out;
        out.group("sync", concurrent.sync);
        assert(out.used < sizeof(out.text));
        for (auto& slot : concurrent.sync.slots) {
            if (slot.count.load(std::memory_order_acquire)) {
                assert(slot.key.requested == 8 && slot.key.success && slot.key.error == 0);
                assert(slot.key.after.policy == SCHED_FIFO && slot.key.after.priority == 8);
            }
        }
    } while (!done.load(std::memory_order_acquire));
    writer.join();
    concurrent.report();
    assert(current() == real);
}
