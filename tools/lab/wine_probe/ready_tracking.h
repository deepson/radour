// SPDX-License-Identifier: GPL-3.0-or-later
// Boost.Asio's public custom handler tracking hook. Only count readiness.
// The two descriptors outlive the one reporting thread. No asynchronous log.
#pragma once
#include <cstdint>

namespace lab {
struct tracker {
    int reply_fd = -1;
    int log_fd = -1;
    std::uintmax_t reply_id = 0;
    std::uintmax_t log_id = 0;
    unsigned reply_ready = 0;
    unsigned log_ready = 0;
    unsigned unexpected = 0;
};
inline tracker stats;

template<class Context>
void registered(Context&, std::uintmax_t fd, std::uintmax_t id) {
    if (fd == static_cast<std::uintmax_t>(stats.reply_fd)) stats.reply_id = id;
    if (fd == static_cast<std::uintmax_t>(stats.log_fd)) stats.log_id = id;
}

template<class Context>
void ready(Context&, std::uintmax_t id, unsigned mask) {
    if (mask != 1) ++stats.unexpected;
    else if (id == stats.reply_id) ++stats.reply_ready;
    else if (id == stats.log_id) ++stats.log_ready;
    else ++stats.unexpected;
}
}

#define BOOST_ASIO_INHERIT_TRACKED_HANDLER
#define BOOST_ASIO_ALSO_INHERIT_TRACKED_HANDLER
#define BOOST_ASIO_HANDLER_TRACKING_INIT (void)0
#define BOOST_ASIO_HANDLER_LOCATION(args) (void)0
#define BOOST_ASIO_HANDLER_CREATION(args) (void)0
#define BOOST_ASIO_HANDLER_COMPLETION(args) (void)0
#define BOOST_ASIO_HANDLER_INVOCATION_BEGIN(args) (void)0
#define BOOST_ASIO_HANDLER_INVOCATION_END (void)0
#define BOOST_ASIO_HANDLER_OPERATION(args) (void)0
#define BOOST_ASIO_HANDLER_REACTOR_REGISTRATION(args) ::lab::registered args
#define BOOST_ASIO_HANDLER_REACTOR_DEREGISTRATION(args) (void)0
#define BOOST_ASIO_HANDLER_REACTOR_READ_EVENT 1
#define BOOST_ASIO_HANDLER_REACTOR_WRITE_EVENT 2
#define BOOST_ASIO_HANDLER_REACTOR_ERROR_EVENT 4
#define BOOST_ASIO_HANDLER_REACTOR_EVENTS(args) ::lab::ready args
#define BOOST_ASIO_HANDLER_REACTOR_OPERATION(args) (void)0
