// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once
#include "../protocol.h"

namespace Ace {

constexpr char uri[] = "urn:ardour:a-comp#stereo";
constexpr char adapter[] = "urn:dawlab:ace-isolated-stereo";
enum Port {
	Attack, Release, Knee, Ratio, Threshold, Makeup, Reduction, InLevel, OutLevel, Sidechain, Enable,
	Left, Right, Key, OutLeft, OutRight, Freewheel, Restart, Latency, State, Misses, Count
};

constexpr unsigned knobs[] = {Attack, Release, Knee, Ratio, Threshold, Makeup, Sidechain, Enable};
constexpr float low[] = {.1f, 1, 0, 1, -60, 0, 0, 0};
constexpr float high[] = {100, 2000, 8, 20, 0, 30, 1, 1};
constexpr float defaults[] = {10, 80, 0, 4, 0, 0, 0, 1};
constexpr float marker = -65051;

// D6 transports a pair of 120-frame fragments. The peer must reassemble
// the entire LV2 call: the ACE makeup smoother can snap at a run boundary.
constexpr unsigned frames = 120;
constexpr unsigned footer = 2 * frames;
constexpr unsigned max_call = 1024;
constexpr unsigned delay = 4;
constexpr unsigned latency = delay * frames;
enum Wire { KnobBase = frames, Signature = KnobBase + 8, Total, Offset, Fetch, Cold, BlockID };
constexpr unsigned ack_id = footer + 5;
constexpr unsigned words = 4;
static_assert (ack_id + words <= Bridge::frames && BlockID + words <= Bridge::frames);

// Exact over the float transport, even above 2^24. Zero is reserved for
// live calls. Every send and fetch fragment carries the same identifier.
inline float
word (uint64_t id, unsigned k)
{
	return float ((id >> (16 * k)) & 0xffffu);
}

using Channel = std::array<float, max_call>;
using Meters = std::array<float, 3>;
struct Packet {
	Channel left, right, key;
	std::array<float, 8> control;
	uint64_t offline_id;
	unsigned count;
	bool cold;
};
struct Output {
	Channel left, right;
	Meters meters;
};

inline bool
valid (unsigned k, float value)
{
	return value >= low[k] && value <= high[k] && (k < 6 || value == 0 || value == 1);
}

} // namespace Ace
