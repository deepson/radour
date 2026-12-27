// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once
// Test executable only. Forward to libc and count only on the process()
// caller between warmup and teardown. No injection into Wine or the DAW.
// Compile the timing probe separately without these symbols.
#include <cerrno>
#include <poll.h>
#include <sched.h>
#include <sys/socket.h>

namespace probe {
struct Counts {
    uint64_t send = 0, receive = 0, again = 0, poll = 0, priority = 0;
    uint64_t bytes_out = 0, bytes_in = 0;
};
inline thread_local Counts* active = nullptr;

template<class T> T libc(const char* name) {
    auto fn = reinterpret_cast<T>(dlsym(RTLD_NEXT, name));
    if (!fn) std::abort();
    return fn;
}
}
extern "C" ssize_t sendmsg(int fd, const msghdr* msg, int flags) {
    static const auto call = probe::libc<decltype(&sendmsg)>("sendmsg");
    auto n = call(fd, msg, flags);
    if (auto* c = probe::active) {
        ++c->send;
        if (n > 0) c->bytes_out += n;
    }
    return n;
}
extern "C" ssize_t recvmsg(int fd, msghdr* msg, int flags) {
    static const auto call = probe::libc<decltype(&recvmsg)>("recvmsg");
    auto n = call(fd, msg, flags);
    if (auto* c = probe::active) {
        ++c->receive;
        if (n > 0) c->bytes_in += n;
        if (n < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) ++c->again;
    }
    return n;
}
extern "C" int ppoll(pollfd* fds, nfds_t n, const timespec* limit, const sigset_t* mask) {
    static const auto call = probe::libc<decltype(&ppoll)>("ppoll");
    if (probe::active) ++probe::active->poll;
    return call(fds, n, limit, mask);
}
extern "C" int sched_getparam(pid_t pid, sched_param* params) noexcept {
    static const auto call = probe::libc<decltype(&sched_getparam)>("sched_getparam");
    if (probe::active) ++probe::active->priority;
    return call(pid, params);
}
