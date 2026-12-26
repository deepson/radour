// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once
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

inline bool transfer(int fd, iovec* pieces, size_t count, bool writing) noexcept {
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
            if (left <= 0) return false;
            const timespec limit{left / 1000000000, left % 1000000000};
            pollfd p{fd, short(writing ? POLLOUT : POLLIN), 0};
            const int rc = ppoll(&p, 1, &limit, nullptr);
            if (!rc || (rc < 0 && errno != EINTR)) return false;
            continue;
        }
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

// The verified adapter keeps the client library resident. The owner thread
// checks this counter before publishing an offline render. Each instance
// remains quarantined until destroyed, including after a late reply.
inline std::atomic<unsigned> failed_instances{0};
struct Health {
    static_assert(std::atomic<unsigned>::is_always_lock_free);
    std::atomic<bool> failed{false};
    const int64_t audio_ns = std::getenv("DAWLAB_HOST_LIVE") ? 5000000 : 2000000000;
    void fail() noexcept {
        if (!failed.exchange(true)) ++failed_instances;
    }
    ~Health() { if (failed) --failed_instances; }
};
}
