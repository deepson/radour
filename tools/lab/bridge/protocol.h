// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once

#include <array>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <endian.h>
#include <limits>

namespace Bridge {

constexpr unsigned frames = 256;
using Audio = std::array<float, frames>;

constexpr unsigned max_nodes = 8;

// Single-effect v1 packets remain byte-compatible. In v2 the tag includes
// the number of ordered nodes. Only data packets grow, not the hello.
using Header = std::array<uint32_t, 4>;
constexpr uint32_t request_v1 = 0x01425144;
constexpr uint32_t reply_v1   = 0x01524144;

constexpr uint32_t request_tag (unsigned n) { return n == 1 ? request_v1 : 0x02425100u | n; }
constexpr uint32_t reply_tag (unsigned n) { return n == 1 ? reply_v1 : 0x02524100u | n; }

constexpr size_t request_size (unsigned n)
{
	return sizeof (Header) + sizeof (uint32_t) * frames * (1 + n);
}

inline Header
header (uint32_t tag, uint32_t rate, uint64_t sequence)
{
	return {htole32 (tag), htole32 (rate), htole32 (uint32_t (sequence)), htole32 (uint32_t (sequence >> 32))};
}

struct Request {
	Header id;
	uint32_t samples[frames];
	uint32_t gain[max_nodes][frames];
};

struct Reply {
	Header id;
	uint32_t samples[frames];
};

static_assert (sizeof (Request) == request_size (max_nodes));
static_assert (request_size (1) == 2064 && sizeof (Reply) == 1040);
static_assert (sizeof (float) == 4 && std::numeric_limits<float>::is_iec559);

inline uint32_t
encode (float sample)
{
	uint32_t bits;
	std::memcpy (&bits, &sample, sizeof bits);
	return htole32 (bits);
}

inline float
decode (uint32_t word)
{
	const uint32_t bits = le32toh (word);
	float sample;
	std::memcpy (&sample, &bits, sizeof sample);
	return sample;
}

} // namespace Bridge
