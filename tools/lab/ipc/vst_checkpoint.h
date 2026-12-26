// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once
#include "vst_pins.h"
#include <pluginterfaces/base/ibstream.h>

namespace LabCheckpoint {
using namespace LabPins;
constexpr uint32_t limit = 4096;
struct Blob {
	uint32_t size;
	unsigned char bytes[limit];
};

// A strict stream for this fixture. Short transfers and writes during load
// poison the transaction even if a component ignores a failed operation.
class Stream final : public Adapter::Borrowed<IBStream> {
	Blob& blob;
	bool writing;
	uint32_t cursor = 0;
public:
	bool failed = false;
	Stream (Blob& b, bool output) : Borrowed (IBStream_iid), blob (b), writing (output)
	{
		if (writing) blob.size = 0;
		failed = blob.size > limit;
	}

	tresult fail () { failed = true; return kResultFalse; }
	tresult PLUGIN_API read (void* dst, int32 n, int32* count) override
	{
		if (count) *count = 0;
		if (failed || n < 0 || uint32_t (n) > blob.size - cursor || (!dst && n)) return fail ();
		if (n) std::memcpy (dst, blob.bytes + cursor, n);
		cursor += n;
		if (count) *count = n;
		return kResultOk;
	}
	tresult PLUGIN_API write (void* src, int32 n, int32* count) override
	{
		if (count) *count = 0;
		if (failed || !writing || n < 0 || uint32_t (n) > limit - cursor || (!src && n)) return fail ();
		if (n) std::memcpy (blob.bytes + cursor, src, n);
		cursor += n;
		if (cursor > blob.size) blob.size = cursor;
		if (count) *count = n;
		return kResultOk;
	}
	tresult PLUGIN_API seek (int64 delta, int32 mode, int64* where) override
	{
		int64 base;
		switch (mode) {
		case kIBSeekSet: base = 0; break;
		case kIBSeekCur: base = cursor; break;
		case kIBSeekEnd: base = blob.size; break;
		default: return fail ();
		}
		if (failed || delta < -base || delta > int64 (blob.size) - base) return fail ();
		cursor = base + delta;
		if (where) *where = cursor;
		return kResultOk;
	}
	tresult PLUGIN_API tell (int64* where) override
	{
		if (failed || !where) return fail ();
		*where = cursor;
		return kResultOk;
	}
	bool consumed () const { return !failed && cursor == blob.size; }
};

struct Boundary {
	uint64_t serial, ticket, next_sample;
};

struct Snapshot {
	static constexpr uint32_t profile = 0x43500102; // v1, fixed stereo pair at 48 kHz
	uint32_t format;
	Boundary at;
	Blob parts[2];
	uint32_t crc;

	// CRC-32 over named fields in native byte order, never padding or tails.
	uint32_t checksum () const
	{
		uint32_t sum = UINT32_MAX;
		auto add = [&] (const void* src, unsigned n) {
			auto data = static_cast<unsigned char const*> (src);
			while (n--) {
				sum ^= *data++;
				for (int i = 0; i < 8; ++i) sum = (sum >> 1) ^ ((sum & 1) ? 0xedb88320u : 0u);
			}
		};
		add (&format, sizeof format);
		add (&at.serial, sizeof at.serial);
		add (&at.ticket, sizeof at.ticket);
		add (&at.next_sample, sizeof at.next_sample);
		for (auto& b : parts) {
			if (b.size > limit) return 0;
			add (&b.size, sizeof b.size);
			add (b.bytes, b.size);
		}
		return ~sum;
	}
	bool valid (Boundary expected) const
	{
		if (format != profile || !at.serial || !at.ticket || at.serial != expected.serial ||
		    at.ticket != expected.ticket || at.next_sample != expected.next_sample) return false;
		for (auto& b : parts) if (!b.size || b.size > limit) return false;
		return crc == checksum ();
	}
};
static_assert (std::is_trivially_copyable_v<Snapshot>);

// One control request at a time, only between completed audio jobs. The
// worker never has a writable mapping of the parent's confirmed copy.
struct Mailbox {
	alignas (64) std::atomic<uint64_t> request {0}, ack {0};
	Snapshot staging {};

	bool save (Boundary actual, IComponent& first, IComponent& second)
	{
		if (actual.serial <= ack.load (std::memory_order_relaxed) || !actual.ticket ||
		    actual.serial != request.load (std::memory_order_acquire)) return false;
		staging = {};
		staging.format = Snapshot::profile;
		staging.at = actual;
		IComponent* pair[] = {&first, &second};
		for (unsigned j = 0; j < 2; ++j) {
			Stream s (staging.parts[j], true);
			if (pair[j]->getState (&s) != kResultOk || s.failed || !staging.parts[j].size) return false;
		}
		staging.crc = staging.checksum ();
		ack.store (actual.serial, std::memory_order_release);
		return true;
	}

	bool confirm (Boundary expected, Snapshot& last) const
	{
		if (expected.serial <= last.at.serial || expected.ticket <= last.at.ticket ||
		    request.load (std::memory_order_acquire) != expected.serial ||
		    ack.load (std::memory_order_acquire) != expected.serial || !staging.valid (expected)) return false;
		last = staging;
		return true;
	}
};

// Restore into an unpublished fresh process. Discard the whole process on
// either error, including when the first setState already mutated its DSP.
enum class Boot : uint64_t { Pending, Ready, Invalid, First, Second };
inline Boot restore (Snapshot& snapshot, Boundary expected, IComponent& first, IComponent& second)
{
	if (!snapshot.valid (expected)) return Boot::Invalid;
	IComponent* pair[] = {&first, &second};
	for (unsigned i = 0; i < 2; ++i) {
		Stream s (snapshot.parts[i], false);
		if (pair[i]->setState (&s) != kResultOk || !s.consumed ()) return i ? Boot::Second : Boot::First;
	}
	return Boot::Ready;
}

// Audio-side policy only. The supervisor must retain the old mapping until
// the worker is reaped. No control request, clock, waitpid or retry here.
constexpr unsigned budget = 64;
struct Completion {
	Reply reply {};
	Bank panic {};
	float silence[2][max_frames] {};
	unsigned probes = 0;
	float const* plane (unsigned channel) const noexcept
	{
		return reply.output.audio ? reply.output.audio->audio[channel] : silence[channel];
	}
	bool collect (Client& client, uint64_t ticket) noexcept
	{
		reply = {};
		panic.clear ();
		probes = 0;
		while (probes < budget) {
			++probes;
			if (client.ready ()) {
				if (client.finish (ticket, reply) == Status::Ok) return true;
				break;
			}
		}
		client.disconnect ();
		client.panic (panic);
		return false; // caller uses the preallocated silence planes
	}
};
} // namespace LabCheckpoint
