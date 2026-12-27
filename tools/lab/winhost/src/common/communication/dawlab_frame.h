// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once
#include <array>
#ifndef __WINE__
#include "deadline.h"
#endif
#include <cstdint>
#include <stdexcept>
#include <asio/buffer.hpp>
#include <asio/read.hpp>
#include <asio/write.hpp>

// DAW Lab wire v1. Only the metadata and acknowledgements travel here.
// The first 192 bytes (including a version and size) fit in one stream
// read. Large events, chunks and state follow without a temporary copy.
// Both peers are Linux x86_64, including the Winelib side.
namespace dawlab {
inline constexpr uint64_t magic = 0x01424c574144ULL;
using Header = std::array<uint64_t,2>;
inline constexpr size_t initial = 192 - sizeof(Header);
inline constexpr uint64_t maximum = UINT32_MAX;

#ifndef __WINE__
// VST2 DSP requests fit the short frame. A partial write or malformed ACK
// retires this instance. Never read a late ACK as the next block's response.
inline bool read_ack(int fd, bool* pending = nullptr) noexcept {
    Header head{};
    std::array<unsigned char, initial> padding{};
    iovec in[] = {{head.data(), sizeof(head)}, {padding.data(), initial}};
    return transfer(fd, in, 2, false, pending) && head[0] == magic && head[1] == 0;
}
inline bool exchange_ack(int fd, void* data, size_t size, bool* pending = nullptr) noexcept {
    if (pending) *pending = false;
    if (size > initial) return false;
    Header head{magic, size};
    std::array<unsigned char, initial> padding{};
    iovec out[] = {{head.data(), sizeof(head)}, {data, size}, {padding.data(), initial-size}};
    return transfer(fd, out, 3, true) && read_ack(fd, pending);
}

// VST3 shares one socket between process() and IComponent calls. If the
// entire reply is late, quarantine this socket AND the corresponding SHM
// until one complete old frame has been discarded. Partial transfers,
// unknown lengths and disconnects always retire the connection.
enum class ProcessResult { complete, pending, broken, busy };
class ProcessGate {
    int64_t until_ = 0;
   public:
    ProcessResult sent(ProcessResult outcome) noexcept {
        if (outcome == ProcessResult::pending) until_ = monotonic_ns() + 50000000;
        if (outcome == ProcessResult::broken) until_ = -1;
        return outcome;
    }

    ProcessResult ready(int fd, bool audio) noexcept {
        if (!until_) return ProcessResult::complete;
        if (until_ < 0) return ProcessResult::broken;
        // DSP never waits on the previous call. A control query may follow
        // immediately after transport stops, with no more audio cycles.
        Deadline deadline(audio ? 0 : std::max<int64_t>(0, until_ - monotonic_ns()));
        Header head{};
        std::array<unsigned char, initial> ignored{};
        iovec in[] = {{head.data(), sizeof(head)}, {ignored.data(), initial}};
        bool untouched = false;
        if (!transfer(fd, in, 2, false, &untouched)) {
            if (audio && untouched && monotonic_ns() < until_) return ProcessResult::pending;
            return sent(ProcessResult::broken);
        }
        // A stale event list larger than the fixed frame would require
        // further reads. Fail closed instead of parsing variable payloads
        // on a later audio callback.
        if (head[0] != magic || !head[1] || head[1] > initial)
            return sent(ProcessResult::broken);
        until_ = 0;
        return ProcessResult::complete;
    }
};
#endif

template<class Socket, class Buffer>
void send(Socket& socket, Buffer& buffer, size_t size) {
    if (size > maximum || size > buffer.size())
        throw std::length_error("DAW Lab IPC payload");
    const Header head{magic,size};
    // Never send capacity or stale bytes from the previous block.
    static constexpr std::array<unsigned char,initial> padding{};
    std::array<asio::const_buffer,3> parts{
        asio::buffer(head), asio::buffer(buffer.data(),size),
        asio::buffer(padding, size < initial ? initial-size : 0)};
#ifndef __WINE__
    if (deadline_ns) {
        iovec vec[3];
        for (size_t i = 0; i < 3; ++i)
            vec[i] = {const_cast<void*>(parts[i].data()), parts[i].size()};
        if (!transfer(socket.native_handle(), vec, 3, true))
            throw std::system_error(std::make_error_code(std::errc::connection_aborted));
        return;
    }
#endif
    asio::write(socket,parts);
}

template<class Socket, class Buffer>
size_t receive(Socket& socket, Buffer& buffer, bool* late = nullptr) {
    if (late) *late = false;
    Header head{};
    buffer.resize(initial);
    std::array<asio::mutable_buffer,2> parts{
        asio::buffer(head),asio::buffer(buffer.data(),initial)};
#ifndef __WINE__
    if (deadline_ns) {
        iovec vec[] = {{head.data(), sizeof(head)}, {buffer.data(), initial}};
        if (!transfer(socket.native_handle(), vec, 2, false, late)) {
            if (late && *late) return 0;
            throw std::system_error(std::make_error_code(std::errc::connection_aborted));
        }
    } else
#endif
        asio::read(socket,parts);
    if (head[0] != magic || head[1] > maximum)
        throw std::runtime_error("DAW Lab IPC version or length");
    const size_t size=head[1];
    buffer.resize(size);
    if (size>initial) {
#ifndef __WINE__
        if (deadline_ns) {
            iovec vec{buffer.data()+initial, size-initial};
            if (!transfer(socket.native_handle(), &vec, 1, false))
                throw std::system_error(std::make_error_code(std::errc::connection_aborted));
        } else
#endif
            asio::read(socket,asio::buffer(buffer.data()+initial,size-initial));
    }
    return size;
}
}
