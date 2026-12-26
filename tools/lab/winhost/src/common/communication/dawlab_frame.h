// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once
#include <array>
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
    asio::write(socket,parts);
}

template<class Socket, class Buffer>
size_t receive(Socket& socket, Buffer& buffer) {
    Header head{};
    buffer.resize(initial);
    std::array<asio::mutable_buffer,2> parts{
        asio::buffer(head),asio::buffer(buffer.data(),initial)};
    asio::read(socket,parts);
    if (head[0] != magic || head[1] > maximum)
        throw std::runtime_error("DAW Lab IPC version or length");
    const size_t size=head[1];
    buffer.resize(size);
    if (size>initial)
        asio::read(socket,asio::buffer(buffer.data()+initial,size-initial));
    return size;
}
}
