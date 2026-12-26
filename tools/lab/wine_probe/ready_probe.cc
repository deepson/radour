// SPDX-License-Identifier: GPL-3.0-or-later
// Model for synchronous ACKs sharing a reactor with asynchronous output.
// Local pipes only. No plugin, Win32 runtime, network, or audio interfaces.
#define BOOST_ASIO_CUSTOM_HANDLER_TRACKING "ready_tracking.h"
#include <boost/asio/io_context.hpp>
#include <boost/asio/posix/stream_descriptor.hpp>
#include <boost/asio/read.hpp>
#include <boost/asio/version.hpp>
#include <boost/version.hpp>
#include <cstdio>
#include <cstdlib>
#include <latch>
#include <source_location>
#include <string_view>
#include <thread>
#include <sys/resource.h>
#include <time.h>
#include <unistd.h>

#ifndef BOOST_ASIO_HAS_EPOLL
#error Requires the Linux epoll backend
#endif

namespace asio = boost::asio;
using pipe_reader = asio::posix::stream_descriptor;

static void require(bool ok, std::source_location where = std::source_location::current()) {
    if (!ok) {
        std::fprintf(stderr, "readiness or signal check failed on line %u\n", where.line());
        std::_Exit(1);
    }
}

static std::uint64_t cpu_ns() {
    timespec ts{};
    require(clock_gettime(CLOCK_THREAD_CPUTIME_ID, &ts) == 0);
    return std::uint64_t(ts.tv_sec) * 1000000000 + ts.tv_nsec;
}

struct pipe_pair {
    int fd[2];
    pipe_pair() { require(::pipe(fd) == 0); }
    // Reader ownership transfers to the Asio descriptor.
    ~pipe_pair() { ::close(fd[1]); }
    void send(std::uint32_t x) const {
        require(::write(fd[1], &x, sizeof x) == sizeof x);
    }
};

struct logger {
    pipe_reader& input;
    std::uint32_t word = 0;
    unsigned done = 0;
    bool stopped = false;

    void next() {
        asio::async_read(input, asio::buffer(&word, sizeof word),
            [this](const boost::system::error_code& ec, std::size_t n) {
                require(!ec && n == sizeof word);
                if (word == 0) { stopped = true; return; }
                require(word == ++done);
                next();
            });
    }
};

static void run(bool split, bool threaded, bool noisy) {
    constexpr unsigned calls = 4 * 8192;
    pipe_pair reply, out;
    lab::stats = {reply.fd[0], out.fd[0]};
    asio::io_context diagnostics, synchronous;
    pipe_reader rx(split ? synchronous : diagnostics, reply.fd[0]);
    pipe_reader log(diagnostics, out.fd[0]);
    require(lab::stats.reply_id && lab::stats.log_id && lab::stats.reply_id != lab::stats.log_id);
    logger listener{log};
    listener.next();

    std::latch started(1);
    std::uint64_t cpu = 0;
    long voluntary = 0;
    std::thread worker;
    if (threaded) {
        worker = std::thread([&] {
            rusage first{}, last{};
            require(getrusage(RUSAGE_THREAD, &first) == 0);
            auto t = cpu_ns();
            started.count_down();
            diagnostics.run();
            cpu = cpu_ns() - t;
            require(getrusage(RUSAGE_THREAD, &last) == 0);
            voluntary = last.ru_nvcsw - first.ru_nvcsw;
        });
        started.wait();
    }

    unsigned sent = 0;
    for (std::uint32_t i = 1; i <= calls; ++i) {
        reply.send(i);
        // Controlled order only. The threaded experiment has no coordination
        // inside this loop. In both cases the synchronous caller consumes ACKs.
        if (!threaded) {
            diagnostics.poll();
            require(listener.done == sent && !listener.stopped);
        }
        std::uint32_t received = 0;
        require(asio::read(rx, asio::buffer(&received, sizeof received)) == sizeof received);
        require(received == i);
        if (noisy && i % 128 == 0) {
            out.send(++sent);
            if (!threaded) {
                diagnostics.poll();
                require(listener.done == sent);
            }
        }
    }

    out.send(0); // Last control word, counted separately from the log.
    if (threaded) worker.join();
    else diagnostics.run();
    require(listener.stopped && listener.done == sent && !lab::stats.unexpected);
    if (!threaded) require(lab::stats.reply_ready == (split ? 0u : calls));
    if (!threaded) require(lab::stats.log_ready == sent + 1);
    if (split) require(lab::stats.reply_ready == 0);
    std::printf("{\"asio\":%d,\"boost\":%d,\"order\":\"%s\",\"context\":\"%s\","
                "\"ack_checked\":%u,\"ack_ready_in_logger\":%u,\"lines_checked\":%u,"
                "\"log_ready_including_stop\":%u,\"worker_cpu_ns\":%llu,\"worker_nvcsw\":%ld}\n",
                BOOST_ASIO_VERSION, BOOST_VERSION, threaded ? "concurrent" : "controlled",
                split ? "split" : "mixed", calls, lab::stats.reply_ready, listener.done,
                lab::stats.log_ready, static_cast<unsigned long long>(cpu), voluntary);
}

int main(int argc, char** argv) {
    bool reverse = argc == 2 && std::string_view(argv[1]) == "--reverse";
    if (argc != 1 && !reverse) return 2;
    for (bool threaded : {false, true}) {
        for (bool noisy : {false, true}) {
            run(reverse, threaded, noisy);
            run(!reverse, threaded, noisy);
        }
    }
}
