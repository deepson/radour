/* SPDX-License-Identifier: GPL-2.0-or-later */
#pragma once

#include <algorithm>
#include <array>
#include <atomic>
#include <cstdint>
#include <cstring>

namespace ARDOUR {

/* One disk writer, one display reader. This queue is never a source of
 * audio for playback or saving. A stalled reader loses entire periods,
 * preserving the source offsets of all subsequent periods. */
class CapturePreview
{
	static_assert (ATOMIC_INT_LOCK_FREE == 2, "need lock-free counters");
	static constexpr unsigned capacity = 512;
	static constexpr unsigned width = 512;
	struct Packet {
		uint64_t offset;
		unsigned size;
		float samples[width];
	};
	std::array<Packet, capacity> packets {};
	std::atomic<unsigned> published {0};
	uint64_t position = 0;
	alignas (64) std::atomic<unsigned> consumed {0};

public:
	/* Process thread only. Storage is allocated and touched at arm time. */
	void push (float const* data, unsigned count)
	{
		unsigned index = published.load (std::memory_order_relaxed);
		unsigned free = capacity - (index - consumed.load (std::memory_order_acquire));
		if (count > free * width) {
			position += count;
			return;
		}
		while (count) {
			auto& packet = packets[index++ % capacity];
			packet.offset = position;
			packet.size = std::min (count, unsigned (width));
			std::memcpy (packet.samples, data, packet.size * sizeof (float));
			position += packet.size;
			data += packet.size;
			count -= packet.size;
		}
		published.store (index, std::memory_order_release);
	}

	/* One contiguous source span per read. Leave discontinuities visible. */
	unsigned read (float* out, unsigned limit, uint64_t& offset)
	{
		unsigned index = consumed.load (std::memory_order_relaxed);
		unsigned end = published.load (std::memory_order_acquire);
		unsigned n = 0;
		while (index != end) {
			auto const& packet = packets[index % capacity];
			if (n == 0) offset = packet.offset;
			if (packet.size > limit - n || offset + n != packet.offset) break;
			std::memcpy (out + n, packet.samples, packet.size * sizeof (float));
			n += packet.size;
			++index;
		}
		consumed.store (index, std::memory_order_release);
		return n;
	}
};
} // namespace ARDOUR
