// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once
#include <atomic>
#include <cstdint>

// Private ABI of the co-installed engine, proxy and DSP worker. Pointers stay
// in the engine. A worker sees only Block and the fixed-size socket messages.
namespace NativeAce {

struct Status {
    bool enabled=false, live=false;
    std::atomic<bool> recording {false};
    std::atomic<unsigned> instances {0}, failed {0};
    std::atomic<uint64_t> late {0}, skipped {0};
};
static_assert (std::atomic<uint64_t>::is_always_lock_free);
inline constexpr uint32_t version=1;
using Setup = bool (*) (uint32_t, Status*);

inline constexpr char uri[]="urn:ardour:a-reverb";
inline constexpr unsigned maximum=65536;
inline constexpr int socket_fd=3, memory_fd=4;
struct Block {
    float audio[4][maximum];
    float mix, room, enable;
};
struct Start {
    uint32_t revision;
    uint32_t bytes;
    double rate;
};
struct Request {
    uint64_t serial;
    uint32_t samples;
    uint32_t reset;
};

} // namespace NativeAce
