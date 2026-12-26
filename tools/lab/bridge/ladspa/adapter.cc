// SPDX-License-Identifier: GPL-3.0-or-later
#include "layout.h"
#include "../process.h"

#include <lv2/atom/atom.h>
#include <lv2/core/lv2.h>
#include <lv2/state/state.h>
#include <lv2/urid/urid.h>
#include <algorithm>
#include <atomic>
#include <chrono>
#include <cmath>
#include <csignal>
#include <dlfcn.h>
#include <filesystem>
#include <pthread.h>
#include <thread>

namespace {
using namespace Bridge;
using namespace Voice;
using namespace std::chrono_literals;
using Clock = std::chrono::steady_clock;

constexpr unsigned delay = 4;
constexpr unsigned capacity = 8;
static_assert (capacity > delay && frames == payload + 1);
static_assert (std::atomic<float>::is_always_lock_free && std::atomic<uint64_t>::is_always_lock_free &&
               std::atomic<Status>::is_always_lock_free);
enum Aux { Freewheel = 5, Restart, Latency, State, Misses, Count };

struct Packet {
	Audio samples;
	std::array<Audio, controls> knobs;
};

struct Job {
	Packet input;
	Audio output;
	bool valid;
};

// The service thread owns the process. The audio thread owns the delay
// line. One producer and one consumer publish whole jobs via sent / done.
class Worker {
	Process child;
	std::array<Job, capacity> slots {};
	std::atomic<uint64_t> sent {0}, done {0};
	std::atomic<bool> stop {false};
	std::atomic<Status> state {Status::Starting};
	std::thread thread;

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
					slots[id % capacity].valid = false;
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
				auto rc = child.run (id, j.input.samples, j.input.knobs.data (), j.output);
				if (rc == Status::Running && !(j.output[payload] >= 0 && j.output[payload] <= limit)) {
					rc = Status::BadReply;
				}
				j.valid = rc == Status::Running;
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
		: child (path, rate, controls), thread (&Worker::work, this)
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

	uint64_t submit (const Packet& packet)
	{
		const auto id = sent.load () + 1;
		if (status () != Status::Running || id - done.load () > capacity) {
			return 0;
		}
		slots[id % capacity].input = packet;
		sent.store (id);
		return id;
	}

	const Audio* result (uint64_t id, bool offline) const
	{
		if (!id) {
			return nullptr;
		}
		if (offline) {
			const auto end = Clock::now () + 300ms;
			while (done.load () < id && status () == Status::Running && Clock::now () < end) {
				std::this_thread::sleep_for (50us);
			}
		}
		const auto& j = slots[id % capacity];
		return done.load () >= id && j.valid ? &j.output : nullptr;
	}
};

struct Block {
	Packet packet;
	uint64_t id;
	bool used;
};

struct Instance {
	Worker worker;
	const uint32_t key, type;
	float* ports[Count] {};
	std::array<Block, delay> ring {};
	std::atomic<float> snapshot {0};
	float initial = 0;
	bool restored = false;
	unsigned slot = 0, pos = 0, misses = 0;
	bool restarting = false;
	const Audio* wet = nullptr;

	Instance (const char* path, uint32_t rate, uint32_t key, uint32_t type)
		: worker (path, rate), key (key), type (type) {}

	void reset (float seed)
	{
		ring = {};
		slot = pos = misses = 0;
		wet = nullptr;
		restarting = false;
		initial = seed;
		snapshot.store (seed);
	}

	void submit (Block& b, bool offline)
	{
		auto& p = b.packet;
		p.samples[payload] = marker;
		p.knobs[0][payload] = initial;
		p.knobs[1][payload] = uid;
		p.knobs[2][payload] = marker;
		b.id = worker.submit (p);
		b.used = true;
		// If input was lost, never carry a stale detector across the gap.
		initial = b.id ? keep : 0;
		if (offline) {
			// Publish the state at the processed input boundary, without
			// waiting for the delayed output to reach the next plugin.
			auto output = worker.result (b.id, true);
			snapshot.store (output ? (*output)[payload] : 0);
		}
		pos = 0;
		slot = (slot + 1) % delay;
	}
};

LV2_Handle
instantiate (const LV2_Descriptor*, double rate, const char* path, const LV2_Feature* const* features)
{
	if (!path || path[0] != '/' || !features || !(rate >= 8000 && rate <= 192000) || rate != uint32_t (rate)) {
		return nullptr;
	}
	for (auto f = features; *f; ++f) {
		if (!std::strcmp ((*f)->URI, LV2_URID__map)) {
			auto map = static_cast<LV2_URID_Map*> ((*f)->data);
			if (!map || !map->map) {
				return nullptr;
			}
			const auto key = map->map (map->handle, property);
			const auto type = map->map (map->handle, LV2_ATOM__Float);
			if (!key || !type || key == type) {
				return nullptr;
			}
			try {
				// Bind the launcher directory to the trusted loaded adapter,
				// not to a path supplied independently by a caller.
				Dl_info info {};
				if (!dladdr (property, &info) || !info.dli_fname) {
					return nullptr;
				}
				const auto bundle = std::filesystem::canonical (info.dli_fname).parent_path ();
				if (bundle != std::filesystem::canonical (path) ||
				    std::filesystem::is_symlink (bundle / "bridge-host")) {
					return nullptr;
				}
				const auto local = bundle.string () + "/";
				return new Instance (local.c_str (), uint32_t (rate), key, type);
			} catch (...) {
				return nullptr;
			}
		}
	}
	return nullptr;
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
	s.reset (s.restored ? s.initial : 0);
	s.restored = false;
}

void run (LV2_Handle handle, uint32_t count)
{
	auto& s = *static_cast<Instance*> (handle);
	auto p = s.ports;
	const bool offline = *p[Freewheel] > .5f;
	const bool restart = *p[Restart] > .5f;
	if (restart && !s.restarting && s.worker.restart ()) {
		s.initial = 0;
		s.snapshot.store (0);
	}
	s.restarting = restart;
	float values[controls];
	for (unsigned n = 0; n < controls; ++n) {
		const float v = *p[Threshold + n];
		values[n] = std::isfinite (v) ? std::clamp (v, low[n], high[n]) : defaults[n];
	}
	for (uint32_t i = 0; i < count; ++i) {
		auto& b = s.ring[s.slot];
		if (!s.pos) {
			s.restored = false;
			s.wet = s.worker.result (b.id, offline);
			if (b.used && !s.wet && s.misses < 16777215) {
				++s.misses;
			}
			if (!offline && b.used) {
				s.snapshot.store (s.wet ? (*s.wet)[payload] : 0);
			}
		}
		const float x = p[Input][i];
		p[Output][i] = (s.wet ? *s.wet : b.packet.samples)[s.pos];
		b.packet.samples[s.pos] = std::isfinite (x) ? std::clamp (x, -limit, limit) : 0;
		for (unsigned n = 0; n < controls; ++n) {
			b.packet.knobs[n][s.pos] = values[n];
		}
		if (++s.pos == payload) {
			s.submit (b, offline);
		}
	}
	*p[Latency] = payload * delay;
	*p[State] = static_cast<float> (s.worker.status ());
	*p[Misses] = float (s.misses);
}

LV2_State_Status
save (LV2_Handle handle, LV2_State_Store_Function store, LV2_State_Handle ctx, uint32_t, const LV2_Feature* const*)
{
	auto& s = *static_cast<Instance*> (handle);
	const float peak = s.snapshot.load ();
	return store (ctx, s.key, &peak, sizeof peak, s.type, LV2_STATE_IS_POD | LV2_STATE_IS_PORTABLE);
}

LV2_State_Status
restore (LV2_Handle handle, LV2_State_Retrieve_Function get, LV2_State_Handle ctx, uint32_t, const LV2_Feature* const*)
{
	auto& s = *static_cast<Instance*> (handle);
	size_t size = 0;
	uint32_t type = 0, flags = 0;
	const void* data = get (ctx, s.key, &size, &type, &flags);
	float seed = 0;
	if (data) {
		if (size != sizeof seed || type != s.type || !(flags & LV2_STATE_IS_POD)) {
			return LV2_STATE_ERR_BAD_TYPE;
		}
		std::memcpy (&seed, data, sizeof seed);
		if (!(seed >= 0 && seed <= limit)) {
			return LV2_STATE_ERR_BAD_TYPE;
		}
	}
	s.reset (seed);
	s.restored = true;
	return LV2_STATE_SUCCESS;
}

const void* extension (const char* name)
{
	static const LV2_State_Interface state = {save, restore};
	return !std::strcmp (name, LV2_STATE__interface) ? &state : nullptr;
}

void cleanup (LV2_Handle handle) { delete static_cast<Instance*> (handle); }
const LV2_Descriptor descriptor = {uri, instantiate, connect, activate, run, nullptr, cleanup, extension};
} // namespace

LV2_SYMBOL_EXPORT const LV2_Descriptor*
lv2_descriptor (uint32_t index)
{
	return index == 0 ? &descriptor : nullptr;
}
