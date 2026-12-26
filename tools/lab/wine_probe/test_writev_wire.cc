// SPDX-License-Identifier: GPL-3.0-or-later
// Exercise the real yabridge templates and Asio's synchronous short-I/O
// loops. No bridge library, plug-in or Wine process is loaded by this test.
#include "src/common/communication/vst2.h"

#include <algorithm>
#include <array>
#include <bit>
#include <limits>
#include <stdexcept>
#include <string>
#include <vector>

namespace {
using Bytes = std::vector<uint8_t>;
constexpr size_t unlimited = std::numeric_limits<size_t>::max();
static_assert(std::endian::native == std::endian::little && sizeof(double) == 8);
static_assert(sizeof(int) == 4 && sizeof(float) == 4);

void check(bool ok, const char* message) {
    if (!ok) throw std::runtime_error(message);
}

// Keep writes observable at precisely the same Asio boundary for both builds.
// A write may consume part of either buffer. After fail_at bytes the next
// attempt fails, even when it would finish an earlier partial transfer.
struct Sink {
    size_t limit = unlimited, fail_at = unlimited, calls = 0;
    Bytes wire;
    std::vector<size_t> first;
    template<class Buffers>
    size_t write_some(const Buffers& buffers, asio::error_code& ec) {
        ++calls;
        if (wire.size() == fail_at) {
            ec = asio::error::broken_pipe;
            return 0;
        }
        ec.clear();
        const size_t count = std::min({limit, fail_at - wire.size(), asio::buffer_size(buffers)});
        check(count > 0, "empty write_some");
        if (calls == 1) {
            auto end = asio::buffer_sequence_end(buffers);
            for (auto it = asio::buffer_sequence_begin(buffers); it != end; ++it)
                first.push_back(asio::buffer_size(*it));
        }
        const auto start = wire.size();
        wire.resize(start + count);
        return asio::buffer_copy(asio::buffer(wire.data() + start, count), buffers);
    }
};

struct Source {
    const Bytes& wire;
    size_t limit, pos = 0, calls = 0;
    template<class Buffers>
    size_t read_some(const Buffers& buffers, asio::error_code& ec) {
        ++calls;
        if (pos == wire.size()) {
            ec = asio::error::eof;
            return 0;
        }
        ec.clear();
        const auto count = asio::buffer_copy(
            buffers, asio::buffer(wire.data() + pos, std::min(limit, wire.size() - pos)));
        check(count > 0, "empty read_some");
        pos += count;
        return count;
    }
};

// Independent oracle for the 7529c2d6 format. Never copy a padded struct
// or rely on Bitsery to generate the expected data.
template<class T>
void append(Bytes& out, T value) {
    const auto bytes = std::bit_cast<std::array<uint8_t, sizeof(T)>>(value);
    out.insert(out.end(), bytes.begin(), bytes.end());
}

Bytes frame(const Vst2ProcessRequest& req) {
    Bytes out;
    append<uint64_t>(out, 11 + (req.current_time_info ? 88 : 0) +
                              (req.new_realtime_priority ? 4 : 0));
    append(out, req.sample_frames);
    append<uint8_t>(out, req.double_precision);
    append<uint8_t>(out, req.current_time_info.has_value());
    if (req.current_time_info) {
        const auto& t = *req.current_time_info;
        for (double v : {t.samplePos, t.sampleRate, t.nanoSeconds, t.ppqPos, t.tempo,
                         t.barStartPos, t.cycleStartPos, t.cycleEndPos})
            append(out, v);
        append(out, t.timeSigNumerator);
        append(out, t.timeSigDenominator);
        for (auto ch : t.empty3) append(out, ch);
        append(out, t.flags);
    }
    append(out, req.current_process_level);
    append<uint8_t>(out, req.new_realtime_priority.has_value());
    if (req.new_realtime_priority) append(out, *req.new_realtime_priority);
    return out;
}

size_t truncated(const Vst2ProcessRequest& req) {
    auto wire = frame(req);
    for (size_t cut = 0; cut < wire.size(); ++cut) {
        Bytes prefix(wire.begin(), wire.begin() + cut);
        Sink sink{7, cut};
        try {
            write_object(sink, req);
            throw std::runtime_error("lost write failure");
        } catch (const std::system_error& error) {
            check(error.code() == asio::error::broken_pipe && sink.wire == prefix,
                  "wrong partial write or error");
        }
        Source source{prefix, 7};
        try {
            read_object<Vst2ProcessRequest>(source);
            throw std::runtime_error("truncated message accepted");
        } catch (const std::system_error& error) {
            check(error.code() == asio::error::eof && source.pos == cut, "wrong partial read or error");
        }
    }
    return wire.size();
}

void run(bool vector) {
    // Include all four optional-field combinations, both precisions and
    // transitions from populated fields to absent ones on the reused object.
    Bytes joined;
    std::vector<Bytes> expected;
    SerializationBuffer<256> scratch;
    scratch.resize(256, 0xee); // only the bytes written by Bitsery may be sent
    size_t writes = 0, fragments = 0, cuts = 0;
    for (int frames : {1, 128, 65536}) for (int mask = 7; mask >= 0; --mask) {
        Vst2ProcessRequest req{};
        req.sample_frames = frames;
        req.double_precision = mask & 1;
        req.current_process_level = 2;
        if (mask & 2) req.new_realtime_priority = 5;
        if (mask & 4)
            req.current_time_info = VstTimeInfo{441.5, 48000, 911.75, -0.5, 123, 16, 20, 32,
                                               7, 8, {1, 3, 5, 7, 9, 11, 2, 4, 6, 8, 10, 12}, 0x2468};
        const auto wire = frame(req);
        const auto size = wire.size();
        Sink normal;
        write_object(normal, req);
        const std::vector<size_t> parts = vector ? std::vector<size_t>{8, size - 8}
                                                  : std::vector<size_t>{8};
        check(normal.first == parts && normal.calls == (vector ? 1 : 2), "unexpected request writes");
        check(normal.wire == wire, "request bytes");
        writes += normal.calls;
        joined.insert(joined.end(), normal.wire.begin(), normal.wire.end());
        expected.push_back(wire);

        for (size_t limit = 1; limit < size; ++limit) {
            const auto calls = [limit](size_t n) { return (n + limit - 1) / limit; };
            Sink sink{limit};
            write_object(sink, req, scratch);
            check(sink.calls == (vector ? calls(size) : calls(8) + calls(size - 8)), "short writes");
            check(sink.wire == wire, "fragmented request bytes");
            Source source{sink.wire, limit};
            const auto decoded = read_object<Vst2ProcessRequest>(source);
            check(frame(decoded) == wire && source.pos == size &&
                      source.calls == calls(8) + calls(size - 8), "short reads");
            ++fragments;
        }
        if (frames == 128 && mask == 7) cuts = truncated(req);
    }
    Source stream{joined, 3};
    Vst2ProcessRequest decoded{};
    for (const auto& wire : expected) {
        read_object(stream, decoded, scratch);
        check(frame(decoded) == wire, "concatenation or stale optional");
    }
    check(stream.pos == joined.size(), "unread request data");

    // Ack uses a reused process buffer but must have zero payload. Parameter
    // deliberately has a non-empty payload and must retain the old two writes.
    Sink ack;
    write_object(ack, Ack{}, scratch);
    check(ack.calls == 1 && ack.wire == Bytes(8), "Ack changed");
    Source reply{ack.wire, 1};
    read_object<Ack>(reply);
    check(reply.pos == 8 && reply.calls == 8, "short Ack");
    Sink param;
    write_object(param, Parameter{12, .75f});
    check(param.calls == 2 && param.wire.size() == 17, "non-audio path changed");
    Source in{param.wire, 1};
    const auto p = read_object<Parameter>(in);
    check(p.index == 12 && p.value == .75f, "parameter round trip");
    std::cerr << "frames=" << expected.size() << " write_some=" << writes
              << " short_io=" << fragments << " cuts=" << cuts << " ack=" << ack.calls
              << " parameter=" << param.calls << '\n';
    std::cout.write(reinterpret_cast<const char*>(joined.data()), joined.size());
}
}  // namespace

int main(int argc, char** argv) try {
    check(argc == 2 && (std::string(argv[1]) == "control" || std::string(argv[1]) == "writev"),
          "expected control or writev");
    run(std::string(argv[1]) == "writev");
    return 0;
} catch (const std::exception& e) {
    std::cerr << e.what() << '\n';
    return 1;
}
