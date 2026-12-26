// SPDX-License-Identifier: GPL-3.0-or-later
// Private diagnostic build only. Asio calls these hooks from its reactor.
// Identify the process socket during synchronous accept. Count only on
// wine-stdio and write one aggregate record as the logging worker exits.
#pragma once
#include <atomic>
#include <cstdint>
#include <cstdio>

namespace lab_ack {
struct state {
    std::atomic<std::uintmax_t> token{0};
    std::atomic<unsigned> registrations{0};
};

inline thread_local state* registering = nullptr;
struct bind_scope {
    explicit bind_scope(state& target) { registering = &target; }
    ~bind_scope() { registering = nullptr; }
};

template<class Context>
void registered(Context&, std::uintmax_t, std::uintmax_t token) noexcept {
    if (registering) {
        registering->token.store(token, std::memory_order_relaxed);
        registering->registrations.fetch_add(1, std::memory_order_relaxed);
    }
}

struct listener;
inline thread_local listener* active = nullptr;
struct listener {
    state& target;
    unsigned long long ack{}, other{}, hangup{};
    explicit listener(state& s) : target(s) { active = this; }
    ~listener() {
        active = nullptr;
        std::fprintf(stderr, "LAB_VST2_ACK registered=%u ready=%llu other=%llu error_or_hup=%llu\n",
                     target.registrations.load(std::memory_order_relaxed), ack, other, hangup);
    }
};

template<class Context>
void ready(Context&, std::uintmax_t token, unsigned mask) noexcept {
    if (!active) return;
    if (mask & 4) ++active->hangup;
    else if (mask & 1) {
        if (token && token == active->target.token.load(std::memory_order_relaxed)) ++active->ack;
        else ++active->other;
    }
}
}

#define ASIO_INHERIT_TRACKED_HANDLER
#define ASIO_ALSO_INHERIT_TRACKED_HANDLER
#define ASIO_HANDLER_TRACKING_INIT (void)0
#define ASIO_HANDLER_LOCATION(args) (void)0
#define ASIO_HANDLER_CREATION(args) (void)0
#define ASIO_HANDLER_COMPLETION(args) (void)0
#define ASIO_HANDLER_INVOCATION_BEGIN(args) (void)0
#define ASIO_HANDLER_INVOCATION_END (void)0
#define ASIO_HANDLER_OPERATION(args) (void)0
#define ASIO_HANDLER_REACTOR_REGISTRATION(args) ::lab_ack::registered args
#define ASIO_HANDLER_REACTOR_DEREGISTRATION(args) (void)0
#define ASIO_HANDLER_REACTOR_READ_EVENT 1
#define ASIO_HANDLER_REACTOR_WRITE_EVENT 2
#define ASIO_HANDLER_REACTOR_ERROR_EVENT 4
#define ASIO_HANDLER_REACTOR_EVENTS(args) ::lab_ack::ready args
#define ASIO_HANDLER_REACTOR_OPERATION(args) (void)0
