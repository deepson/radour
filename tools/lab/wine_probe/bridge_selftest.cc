// SPDX-License-Identifier: GPL-3.0-or-later
// Native smoke test. The only possible child is this ELF's own writer.
#include "src/common/process.h"
#include <asio/io_context.hpp>
#include <asio/read.hpp>
#include <asio/posix/stream_descriptor.hpp>
#include <string_view>
#include <unistd.h>

#ifdef NDEBUG
#error "yabridge 5.1.1 uses side effects inside assertions"
#endif

using stream = asio::posix::stream_descriptor;

static bool test_pipes() {
    asio::io_context ctx;
    stream out(ctx), err(ctx);
    Process self("/proc/self/exe");
    self.arg("--child");
    auto result = self.spawn_child_piped(out, err);
    auto* handle = std::get_if<Process::Handle>(&result);
    if (!handle) return false;
    auto status = handle->wait();
    handle->detach();
    if (status != 0) return false;
    char a{}, b{};
    return asio::read(out, asio::buffer(&a, 1)) == 1 && a == 'A' &&
           asio::read(err, asio::buffer(&b, 1)) == 1 && b == 'B';
}

static bool test_tracker(bool split) {
    asio::io_context logs, sync;
    lab_ack::state target;
    stream reply(split ? sync : logs), out(logs);
    int a[2], b[2];
    if (pipe(a) || pipe(b)) return false;
    {
        lab_ack::bind_scope capture(target);
        reply.assign(a[0]);
    }
    out.assign(b[0]);
    char msg{}, ack{};
    unsigned received = 0;
    out.async_read_some(asio::buffer(&msg, 1), [&](const auto& error, auto n) {
        if (!error && n == 1 && msg == 'B') ++received;
    });
    lab_ack::listener observe(target);
    for (unsigned i = 0; i != 128; ++i) {
        if (write(a[1], "A", 1) != 1) return false;
        logs.poll();
        if (asio::read(reply, asio::buffer(&ack, 1)) != 1 || ack != 'A') return false;
    }
    if (write(b[1], "B", 1) != 1) return false;
    logs.run();
    close(a[1]);
    close(b[1]);
    return target.registrations.load() == 1 && observe.ack == (split ? 0u : 128u)
           && observe.other == 1 && !observe.hangup && received == 1;
}

int main(int argc, char** argv) {
    if (argc == 2 && std::string_view(argv[1]) == "--child") {
        return write(1, "A", 1) == 1 && write(2, "B", 1) == 1 ? 0 : 1;
    }
    return argc == 1 && test_pipes() && test_tracker(false) && test_tracker(true) ? 0 : 1;
}
