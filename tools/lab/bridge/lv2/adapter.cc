// SPDX-License-Identifier: GPL-3.0-or-later
// Stereo ACE pilot. D6 service queue specialised for this wire layout.
#include "ace.h"
#include "offline.h"
#include "../process.h"
#include <lv2/atom/atom.h>
#include <lv2/buf-size/buf-size.h>
#include <lv2/core/lv2.h>
#include <lv2/options/options.h>
#include <lv2/urid/urid.h>
#include <algorithm>
#include <atomic>
#include <chrono>
#include <cmath>
#include <csignal>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <inttypes.h>
#include <dlfcn.h>
#include <filesystem>
#include <pthread.h>
#include <thread>

namespace {
using namespace Ace;
using Bridge::Audio;
using Bridge::Process;
using Bridge::Status;
using namespace std::chrono_literals;
using Clock = std::chrono::steady_clock;

constexpr unsigned capacity = 32;
static_assert (capacity > delay && std::atomic<uint64_t>::is_always_lock_free &&
               std::atomic<Status>::is_always_lock_free);

D6_OfflineReason reason (Status code)
{
	switch (code) {
	case Status::Running: return D6_OK;
	case Status::Starting: return D6_STARTING;
	case Status::StartFailed: return D6_START_FAILED;
	case Status::Disconnected: return D6_DISCONNECTED;
	case Status::Timeout: return D6_TIMEOUT;
	case Status::BadReply: return D6_BAD_REPLY;
	}
	return D6_BAD_REPLY;
}

struct Receipt {
	D6_OfflineReason code = D6_OK;
	uint64_t packet = 0;
};

struct Job {
	Packet input;
	Output output;
	Receipt receipt;
};

// The service thread owns the process. The audio thread owns the delay
// line. One producer and one consumer publish whole jobs via sent / done.
class Worker {
	Process child;
	std::array<Job, capacity> slots {};
	std::atomic<uint64_t> sent {0}, done {0};
	std::atomic<bool> stop {false};
	std::atomic<Status> state {Status::Starting};
	uint64_t sequence = 0;
	std::thread thread;

	Status process (Job& j)
	{
		const auto& b = j.input;
		unsigned sent_frames = 0, received = 0;
		j.receipt.packet = 0;
		const auto end = Clock::now () + 200ms;
		while (received < b.count) {
			if (Clock::now () >= end) {
				j.receipt.packet = 0; // between two transfers
				return Status::Timeout;
			}
			const bool fetch = sent_frames == b.count;
			Audio pcm {}, plane {}, reply;
			pcm[footer] = plane[Signature] = marker;
			plane[Total] = b.count;
			plane[Offset] = fetch ? received : sent_frames;
			plane[Fetch] = fetch;
			plane[Cold] = b.cold && !sent_frames;
			if (!fetch) {
				const unsigned n = std::min (frames, b.count - sent_frames);
				std::copy_n (&b.left[sent_frames], n, &pcm[0]);
				std::copy_n (&b.right[sent_frames], n, &pcm[frames]);
				std::copy_n (&b.key[sent_frames], n, &plane[0]);
				std::copy (b.control.begin (), b.control.end (), &plane[KnobBase]);
				sent_frames += n;
			}
			if (b.offline_id) {
				for (unsigned k = 0; k < words; ++k) {
					plane[BlockID + k] = word (b.offline_id, k);
				}
			}
			j.receipt.packet = ++sequence;
			const auto rc = child.run (sequence, pcm, &plane, reply);
			if (rc != Status::Running) {
				return rc;
			}
			if (b.offline_id) {
				if (Clock::now () >= end) {
					return Status::Timeout;
				}
				for (unsigned k = 0; k < words; ++k) {
					if (reply[ack_id + k] != plane[BlockID + k]) {
						return Status::BadReply;
					}
				}
			}
			const float expected = sent_frames < b.count ? -1.f : float (received);
			if (reply[footer + 3] != marker || reply[footer + 4] != expected) {
				return Status::BadReply;
			}
			if (sent_frames == b.count) {
				const unsigned n = std::min (frames, b.count - received);
				std::copy_n (&reply[0], n, &j.output.left[received]);
				std::copy_n (&reply[frames], n, &j.output.right[received]);
				std::copy_n (&reply[footer], 3, j.output.meters.begin ());
				received += n;
			}
		}
		return Status::Running;
	}

	void work ()
	{
		sigset_t mask;
		sigemptyset (&mask);
		sigaddset (&mask, SIGPIPE);
		pthread_sigmask (SIG_BLOCK, &mask, nullptr);
		while (!stop.load ()) {
			if (status () == Status::Starting) {
				while (done.load () < sent.load ()) {
					const auto id = done.load () + 1;
					slots[id % capacity].receipt = {D6_STARTING, 0};
					done.store (id);
				}
				auto rc = child.start ();
				if (rc != Status::Running) {
					child.stop ();
				}
				state.store (rc);
			} else if (status () != Status::Running) {
				std::this_thread::sleep_for (1ms);
			} else if (done.load () < sent.load ()) {
				const auto id = done.load () + 1;
				auto& j = slots[id % capacity];
				const auto rc = process (j);
				// Publish the result and its cause together. Global state may
				// still be Running during process cleanup after a failed job.
				j.receipt.code = reason (rc);
				done.store (id);
				if (rc != Status::Running) {
					child.stop ();
					state.store (rc);
				}
			} else if (child.exited (1)) {
				child.stop ();
				state.store (Status::Disconnected);
			}
		}
		child.stop ();
	}

public:
	Worker (const char* path, uint32_t rate)
		: child (path, rate), thread (&Worker::work, this)
	{
		const auto end = Clock::now () + 1500ms;
		while (status () == Status::Starting && Clock::now () < end) {
			std::this_thread::sleep_for (1ms);
		}
	}

	~Worker ()
	{
		stop.store (true);
		thread.join ();
	}

	Status status () const { return state.load (); }

	bool restart ()
	{
		auto s = status ();
		return s != Status::Running && s != Status::Starting &&
		       state.compare_exchange_strong (s, Status::Starting);
	}

	uint64_t submit (const Packet& packet, Receipt& receipt)
	{
		const auto id = sent.load () + 1;
		const auto rc = status ();
		if (rc != Status::Running || id - done.load () > capacity) {
			receipt.code = rc == Status::Running ? D6_QUEUE_FULL : reason (rc);
			return 0;
		}
		slots[id % capacity].input = packet;
		sent.store (id);
		return id;
	}

	const Output* result (uint64_t id, bool offline, Receipt* receipt = nullptr) const
	{
		// Very small live callbacks may outlive their slot. Never use
		// a later block or wait for it in place of the original.
		if (!id || sent.load () - id >= capacity) {
			return nullptr;
		}
		if (offline) {
			const auto end = Clock::now () + 300ms;
			while (done.load () < id) {
				const auto rc = status ();
				if (rc != Status::Running || Clock::now () >= end) {
					// Prefer a published per-job error over an asynchronous
					// state change that raced with the previous done load.
					if (done.load () >= id) {
						break;
					}
					if (receipt) {
						receipt->code = rc == Status::Running ? D6_TIMEOUT : reason (rc);
					}
					return nullptr;
				}
				std::this_thread::sleep_for (50us);
			}
		}
		const auto& j = slots[id % capacity];
		if (done.load () < id) {
			return nullptr;
		}
		if (receipt) {
			*receipt = j.receipt;
		}
		return j.receipt.code == D6_OK ? &j.output : nullptr;
	}
};

struct Frame {
	float left = 0, right = 0;
	Meters meters {0, -160, -60};
	uint64_t id = 0;
	unsigned offset = 0;
	bool pending = false;
};

// Reading a reply in the same live callback as submit() has no deadline
// slack. Reserve two nominal periods at load time (up to 1024 each).
// Keep the delay fixed for the lifetime of the insert, including export.
constexpr unsigned max_latency = 2 * max_call;

unsigned
initial_latency (const LV2_Feature* const* features)
{
	const LV2_URID_Map* map = nullptr;
	const LV2_Options_Option* options = nullptr;
	for (auto f = features; f && *f; ++f) {
		if (!std::strcmp ((*f)->URI, LV2_URID__map)) {
			map = static_cast<const LV2_URID_Map*> ((*f)->data);
		} else if (!std::strcmp ((*f)->URI, LV2_OPTIONS__options)) {
			options = static_cast<const LV2_Options_Option*> ((*f)->data);
		}
	}
	if (options && map && map->map) {
		const auto key = map->map (map->handle, LV2_BUF_SIZE__nominalBlockLength);
		const auto type = map->map (map->handle, LV2_ATOM__Int);
		for (auto o = options; o->key; ++o) {
			int32_t n;
			if (o->context == LV2_OPTIONS_INSTANCE && o->key == key && o->type == type &&
			    o->size == sizeof n && o->value) {
				std::memcpy (&n, o->value, sizeof n);
				if (n > 0) {
					return std::max (latency, 2 * std::min (max_call, unsigned (n)));
				}
			}
		}
	}
	return latency;
}

struct Instance {
	Worker worker;
	D6_OfflineReport report {};

	void confirm (const Output* ready, const Receipt& r, bool prior_dry)
	{
		auto& a = report;
		if (ready && !prior_dry) {
			++a.confirmed;
			a.confirmed_frames += block.count;
		} else if (!a.first_block) {
			a.first_block = a.blocks;
			a.first_frame = a.frames;
			a.first_size = block.count;
			a.reason = ready ? D6_PRIOR_DRY : (r.code == D6_OK ? D6_BAD_REPLY : r.code);
			a.packet = ready ? 0 : r.packet;
		}
		a.frames += block.count;
	}

	float* ports[Count] {};
	const unsigned delay_samples;
	std::array<Frame, max_latency> ring {};
	Packet block {};
	Output selected {};
	unsigned pos = 0, misses = 0;
	bool cold = true, restarting = false, wet = false;
	Meters meters {0, -160, -60};

	Instance (const char* path, uint32_t rate, unsigned delay_samples)
		: worker (path, rate), delay_samples (delay_samples) {}

	bool output (const Frame& f, unsigned i, bool offline)
	{
		// A live job may be consumed across several calls. Take a single
		// decision at the first sample and hold our own copy throughout.
		if (f.pending && f.offset == 0) {
			const auto result = worker.result (f.id, offline);
			wet = result != nullptr;
			if (wet) {
				selected = *result;
			} else if (misses < 16777215) {
				++misses;
			}
		}
		const bool use = f.pending && wet;
		ports[OutLeft][i] = use ? selected.left[f.offset] : f.left;
		ports[OutRight][i] = use ? selected.right[f.offset] : f.right;
		meters = use ? selected.meters : f.meters;
		return f.pending && !wet;
	}
};

LV2_Handle
instantiate (const LV2_Descriptor*, double rate, const char* path, const LV2_Feature* const* features)
{
	if (!path || path[0] != '/' || (rate != 44100 && rate != 48000)) {
		return nullptr;
	}
	try {
		Dl_info info {};
		if (!dladdr (adapter, &info) || !info.dli_fname) {
			return nullptr;
		}
		const auto bundle = std::filesystem::canonical (info.dli_fname).parent_path ();
		if (bundle != std::filesystem::canonical (path) ||
		    std::filesystem::is_symlink (bundle / "bridge-host")) {
			return nullptr;
		}
		const auto local = bundle.string () + "/";
		return new Instance (local.c_str (), uint32_t (rate), initial_latency (features));
	} catch (...) {
		return nullptr;
	}
}

void connect (LV2_Handle handle, uint32_t port, void* data)
{
	if (port < Count) {
		static_cast<Instance*> (handle)->ports[port] = static_cast<float*> (data);
	}
}

void activate (LV2_Handle handle)
{
	auto& s = *static_cast<Instance*> (handle);
	s.ring = {};
	s.pos = s.misses = 0;
	s.cold = true;
	s.restarting = false;
	s.meters = {0, -160, -60};
	s.wet = false;
}

float sample (float v)
{
	return std::isfinite (v) ? std::clamp (v, -16.f, 16.f) : 0;
}

// Keep report accounting and offline waits out of the live specialization.
template<bool offline>
void process (Instance& s, uint32_t count)
{
	auto p = s.ports;
	const bool restart = *p[Restart] > .5f;
	if (restart && !s.restarting && s.worker.restart ()) {
		s.cold = true;
	}
	s.restarting = restart;
	auto& b = s.block;
	for (unsigned k = 0; k < std::size (knobs); ++k) {
		const float v = *p[knobs[k]];
		b.control[k] = !std::isfinite (v) ? defaults[k] :
		            k < 6 ? std::clamp (v, low[k], high[k]) : float (v > .5f);
	}
	for (unsigned start = 0; start < count;) {
		b.count = std::min (max_call, count - start);
		b.cold = s.cold;
		for (unsigned j = 0; j < b.count; ++j) {
			b.left[j] = sample (p[Left][start + j]);
			b.right[j] = sample (p[Right][start + j]);
			b.key[j] = sample (p[Key][start + j]);
		}
		b.offline_id = offline ? ++s.report.blocks : 0;
		Receipt receipt;
		const auto id = s.worker.submit (b, receipt);
		s.cold = !id;
		const auto ready = offline ? s.worker.result (id, true, &receipt) : nullptr;
		// A pending live block can straddle the switch to freewheel.
		// Track this directly, even if the display counter has saturated.
		bool prior_dry = false;
		for (unsigned j = 0; j < b.count; ++j) {
			auto& f = s.ring[s.pos];
			const bool dry = s.output (f, start + j, offline);
			if constexpr (offline) {
				prior_dry |= dry;
			}
			if (ready) {
				f = {ready->left[j], ready->right[j], ready->meters, 0, j, false};
			} else {
				f = {b.left[j], b.right[j], {0, -160, -60}, offline ? 0 : id, j, true};
			}
			s.pos = (s.pos + 1) % s.delay_samples;
		}
		if constexpr (offline) {
			s.confirm (ready, receipt, prior_dry);
		}
		start += b.count;
	}
	for (unsigned m = 0; m < 3; ++m) {
		*p[Reduction + m] = s.meters[m];
	}
	*p[Latency] = s.delay_samples;
	*p[State] = static_cast<float> (s.worker.status ());
	*p[Misses] = float (s.misses);
}

void run (LV2_Handle handle, uint32_t count)
{
	auto& s = *static_cast<Instance*> (handle);
	if (*s.ports[Freewheel] > .5f) {
		process<true> (s, count);
	} else {
		process<false> (s, count);
	}
}

const void* extension (const char* uri)
{
	static const D6_OfflineInterface api {
		[] (LV2_Handle h) { static_cast<Instance*> (h)->report = {}; },
		[] (LV2_Handle h, D6_OfflineReport* out) { *out = static_cast<Instance*> (h)->report; }
	};
	return !std::strcmp (uri, D6_ACE_OFFLINE_URI) ? &api : nullptr;
}

void cleanup (LV2_Handle handle)
{
	auto* s = static_cast<Instance*> (handle);
	const auto a = s->report;
	delete s;
	// Compatibility path for the unmodified command-line exporter. Only
	// at teardown, never in run(). No path or command is supplied by env.
	const char* token = std::getenv ("D6_ACE_EXPORT_TOKEN");
	if (a.blocks && token && std::strlen (token) == 32 && std::strspn (token, "0123456789abcdef") == 32) {
		std::fprintf (stderr,
		              "D6_ACE_V1 %s %" PRIu64 " %" PRIu64 " %" PRIu64 " %" PRIu64
		              " %" PRIu64 " %" PRIu64 " %" PRIu64 " %u %u\n",
		              token, a.blocks, a.frames, a.confirmed, a.confirmed_frames,
		              a.first_block, a.first_frame, a.packet, a.first_size, a.reason);
	}
}
const LV2_Descriptor descriptor = {adapter, instantiate, connect, activate, run, nullptr, cleanup, extension};
} // namespace

LV2_SYMBOL_EXPORT const LV2_Descriptor*
lv2_descriptor (uint32_t index)
{
	return index == 0 ? &descriptor : nullptr;
}
