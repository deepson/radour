// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once
#include "capture_budget.h"
#include <algorithm>
#include <atomic>
#include <cerrno>
#include <cstdint>
#include <cstdlib>
#include <poll.h>
#include <sys/socket.h>
#include <time.h>

namespace dawlab {
// One absolute deadline for the request and all fragments of the response.
// Only native outbound RPCs enter this scope. Listeners may idle indefinitely.
inline thread_local int64_t deadline_ns = 0;
inline int64_t monotonic_ns() noexcept {
    timespec t{};
    clock_gettime(CLOCK_MONOTONIC, &t);
    return int64_t(t.tv_sec)*1000000000 + t.tv_nsec;
}
struct Deadline {
    int64_t previous = deadline_ns;
    explicit Deadline(int64_t timeout_ns) noexcept {
        const auto limit = monotonic_ns() + timeout_ns;
        if (!previous || previous > limit) deadline_ns = limit;
    }
    ~Deadline() { deadline_ns = previous; }
};

inline bool transfer(int fd, iovec* pieces, size_t count, bool writing,
                     bool* untouched_timeout = nullptr) noexcept {
    bool untouched = true;
    if (untouched_timeout) *untouched_timeout = false;
    while (count) {
        while (count && !pieces->iov_len) { ++pieces; --count; }
        if (!count) break;
        msghdr msg{};
        msg.msg_iov = pieces;
        msg.msg_iovlen = count;
        auto n = writing ? ::sendmsg(fd, &msg, MSG_DONTWAIT | MSG_NOSIGNAL)
                         : ::recvmsg(fd, &msg, MSG_DONTWAIT);
        if (!n) return false;
        if (n < 0) {
            if (errno != EAGAIN && errno != EWOULDBLOCK && errno != EINTR) return false;
            const auto left = deadline_ns - monotonic_ns();
            if (left <= 0) {
                if (untouched_timeout && untouched && errno != EINTR) *untouched_timeout = true;
                return false;
            }
            const timespec limit{left / 1000000000, left % 1000000000};
            pollfd p{fd, short(writing ? POLLOUT : POLLIN), 0};
            const int rc = ppoll(&p, 1, &limit, nullptr);
            // A descheduled reader can wake with a timeout after the
            // reply arrived. Try one final nonblocking read in that case.
            if ((!rc && writing) || (rc < 0 && errno != EINTR)) return false;
            continue;
        }
        untouched = false;
        auto used = size_t(n);
        while (count && used >= pieces->iov_len) {
            used -= pieces->iov_len;
            ++pieces;
            --count;
        }
        if (used) {
            pieces->iov_base = static_cast<char*>(pieces->iov_base) + used;
            pieces->iov_len -= used;
        }
        if (count && monotonic_ns() >= deadline_ns) return false;
    }
    return true;
}

// The engine creates a separate --verify worker for exports. A VST host
// may also mark offline calls explicitly through the process level.
struct Budget {
    static_assert(std::atomic<int64_t>::is_always_lock_free);
    static constexpr int64_t offline_ns = 2000000000;
    const bool live = std::getenv("DAWLAB_HOST_LIVE") != nullptr;
    // Configure on setup, not for individual automation slices.
    double rate = 48000;
    int64_t frames = 512;
    std::atomic<int64_t> period_ns{9600000};
    void configure(double hz, int64_t n) noexcept {
        if (hz >= 8000 && hz <= 768000) rate = hz;
        if (n > 0 && n <= 1048576) frames = n;
        period_ns.store(std::min<int64_t>(50000000, 900000000.0 * frames / rate));
    }
    int64_t audio_ns(bool offline = false) const noexcept {
        return !live || offline ? offline_ns : period_ns.load();
    }
};

// An IPC timeout used to replace a perfectly good block with the dry input,
// even on playback. Distinguish a late *complete* reply from an absent reply.
// Keep the capture limit for stopped transport, missing time info and punch.
// Pure playback can absorb a scheduling stall up to the existing 1024/48k
// allowance. This still counts as a late exchange. It can miss a JACK deadline.
struct AudioWindow {
    const int64_t soft, hard;
    AudioWindow(const Budget& budget, bool offline, bool playing, bool recording) noexcept
        : soft(recording && !offline && budget.live
                   ? capture_ns(budget.audio_ns()) : budget.audio_ns(offline)),
          hard(playing && !recording ? std::max<int64_t>(soft, 19200000) : soft) {}
};

// Private per native DSO, cumulative across slot removal. Only increment on
// anomalies. Never format diagnostics, lock or call the UI in an audio thread.
static_assert(std::atomic<uint64_t>::is_always_lock_free);
inline std::atomic<uint64_t> late_replies{0}, skipped_calls{0};
inline void skip_audio() noexcept {
    skipped_calls.fetch_add(1, std::memory_order_relaxed);
}
struct AudioDeadline {
    const int64_t started = monotonic_ns();
    const int64_t target;
    Deadline deadline;
    explicit AudioDeadline(AudioWindow window) noexcept
        : target(started + window.soft), deadline(window.hard) {}
    void received() const noexcept {
        if (monotonic_ns() > target)
            late_replies.fetch_add(1, std::memory_order_relaxed);
    }
};

// The verified adapter keeps the client library resident. The owner thread
// checks this counter before publishing an offline render. Each instance
// remains quarantined until destroyed, including after a late reply.
inline std::atomic<unsigned> failed_instances{0};
struct Health {
    static_assert(std::atomic<unsigned>::is_always_lock_free);
    std::atomic<bool> failed{false};
    void fail() noexcept {
        if (!failed.exchange(true)) ++failed_instances;
    }
    ~Health() { if (failed) --failed_instances; }
};
}
