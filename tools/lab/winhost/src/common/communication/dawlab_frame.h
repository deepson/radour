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
size_t receive(Socket& socket, Buffer& buffer) {
    Header head{};
    buffer.resize(initial);
    std::array<asio::mutable_buffer,2> parts{
        asio::buffer(head),asio::buffer(buffer.data(),initial)};
#ifndef __WINE__
    if (deadline_ns) {
        iovec vec[] = {{head.data(), sizeof(head)}, {buffer.data(), initial}};
        if (!transfer(socket.native_handle(), vec, 2, false))
            throw std::system_error(std::make_error_code(std::errc::connection_aborted));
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
