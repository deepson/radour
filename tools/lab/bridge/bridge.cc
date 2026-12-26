// SPDX-License-Identifier: GPL-3.0-or-later
#include "process.h"

#include <lv2/core/lv2.h>

#include <algorithm>
#include <atomic>
#include <chrono>
#include <cmath>
#include <csignal>
#include <pthread.h>
#include <thread>

namespace {

using namespace Bridge;
using namespace std::chrono_literals;

constexpr unsigned delay_blocks = 4;
constexpr unsigned capacity = 8;
static_assert (capacity > delay_blocks);
static_assert (std::atomic<uint64_t>::is_always_lock_free && std::atomic<Status>::is_always_lock_free);

template<unsigned N>
struct Input {
	Audio samples;
	std::array<Audio, N> gain;
};

template<unsigned N>
struct Job {
	Input<N> input;
	Audio output;
	bool valid;
};

// Single producer (run), single consumer (service). Tickets start at 1.
// Publication in each direction uses the corresponding atomic counter.
// Only run can reuse a slot, after completion AND at least capacity more
// submissions. It reads a result only delay_blocks packets after submission.
template<unsigned N>
class Service {
public:
	Service (const char* path, uint32_t rate)
		: child (path, rate, N)
		, thread (&Service::serve, this)
	{
		// Only LV2 instantiate waits for the initial handshake.
		const auto deadline = std::chrono::steady_clock::now () + 1500ms;
		while (state.load () == Status::Starting && std::chrono::steady_clock::now () < deadline) {
			std::this_thread::sleep_for (1ms);
		}
	}

	~Service ()
	{
		quit.store (true);
		thread.join ();
	}

	Status status () const { return state.load (); }

	void restart ()
	{
		const Status current = status ();
		if (current != Status::Running && current != Status::Starting) {
			state.store (Status::Starting);
		}
	}

	uint64_t submit (const Input<N>& input, bool offline)
	{
		const uint64_t next = submitted.load () + 1;
		if (offline && next > capacity) {
			// A backlog from a previous live run may still own this slot.
			wait_for (next - capacity);
		}
		if (status () != Status::Running || next - completed.load () > capacity) {
			return 0;
		}
		queue[next % capacity].input = input;
		submitted.store (next);
		return next;
	}

	const Audio* result (uint64_t ticket, bool offline) const
	{
		if (!ticket) {
			return nullptr;
		}
		if (offline) {
			// A freewheeling host can run faster than the child. Never enter
			// this wait during playback, even for an oversized callback.
			wait_for (ticket);
		}
		const Job<N>& job = queue[ticket % capacity];
		return completed.load () >= ticket && job.valid ? &job.output : nullptr;
	}

private:
	void wait_for (uint64_t ticket) const
	{
		const auto limit = std::chrono::steady_clock::now () + 300ms;
		while (completed.load () < ticket && status () == Status::Running &&
		       std::chrono::steady_clock::now () < limit) {
			std::this_thread::sleep_for (50us);
		}
	}

	void serve ()
	{
		// EPIPE belongs here. Do not change SIGPIPE disposition in the DAW.
		sigset_t mask;
		sigemptyset (&mask);
		sigaddset (&mask, SIGPIPE);
		pthread_sigmask (SIG_BLOCK, &mask, nullptr);

		while (!quit.load ()) {
			if (status () == Status::Starting) {
				// No new submissions while starting. Never replay a previous
				// process's outstanding jobs in the replacement.
				while (completed.load () < submitted.load ()) {
					const auto next = completed.load () + 1;
					queue[next % capacity].valid = false;
					completed.store (next);
				}
				const auto started = child.start ();
				if (started != Status::Running) {
					child.stop ();
				}
				state.store (started);
			} else if (status () != Status::Running) {
				std::this_thread::sleep_for (1ms);
			} else if (completed.load () < submitted.load ()) {
				const auto next = completed.load () + 1;
				Job<N>& job = queue[next % capacity];
				const auto rc = child.run (next, job.input.samples, job.input.gain.data (), job.output);
				job.valid = rc == Status::Running;
				completed.store (next);
				if (!job.valid) {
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

	Process child;
	std::array<Job<N>, capacity> queue {};
	std::atomic<uint64_t> submitted {0};
	std::atomic<uint64_t> completed {0};
	std::atomic<Status> state {Status::Starting};
	std::atomic<bool> quit {false};
	std::thread thread;
};

enum Port { In, Out, Gain, Freewheel, Restart, Latency, State, Misses, PortCount };

template<unsigned N>
struct Block {
	Input<N> dry;
	uint64_t ticket;
	bool submitted;
};

template<unsigned N>
struct Instance {
	Service<N> service;
	// Port indices 0..7 match the original plugin. Additional gains follow.
	float* ports[PortCount + N - 1] {};
	std::array<Block<N>, delay_blocks> delay {};
	unsigned block = 0;
	unsigned offset = 0;
	const Audio* wet = nullptr;
	unsigned misses = 0;
	bool restarting = false;

	Instance (const char* path, uint32_t rate) : service (path, rate) {}
};

template<unsigned N>
LV2_Handle
instantiate (const LV2_Descriptor*, double rate, const char* path, const LV2_Feature* const*)
{
	if (!path || path[0] != '/' || !(rate >= 1 && rate <= 768000)) {
		return nullptr;
	}
	try {
		return new Instance<N> (path, uint32_t (rate));
	} catch (...) {
		return nullptr;
	}
}

template<unsigned N>
void
connect (LV2_Handle handle, uint32_t port, void* data)
{
	if (port < PortCount + N - 1) {
		static_cast<Instance<N>*> (handle)->ports[port] = static_cast<float*> (data);
	}
}

template<unsigned N>
void
activate (LV2_Handle handle)
{
	auto& self = *static_cast<Instance<N>*> (handle);
	self.delay = {};
	self.wet = nullptr;
	self.block = self.offset = self.misses = 0;
	self.restarting = false;
}

template<unsigned N>
void
run (LV2_Handle handle, uint32_t count)
{
	auto& self = *static_cast<Instance<N>*> (handle);
	auto p = self.ports;
	float gains[N];
	for (unsigned n = 0; n < N; ++n) {
		const float v = *p[n == 0 ? unsigned (Gain) : PortCount + n - 1];
		gains[n] = std::isfinite (v) ? std::clamp (v, 0.f, 4.f) : 1.f;
	}
	const bool offline = *p[Freewheel] > 0.5f;
	const bool restart = *p[Restart] > 0.5f;
	if (restart && !self.restarting) {
		self.service.restart ();
	}
	self.restarting = restart;
	for (uint32_t i = 0; i < count; ++i) {
		Block<N>& slot = self.delay[self.block];
		// Decide once for the entire packet. A late reply must never appear
		// halfway through the dry fallback or at another timeline position.
		if (!self.offset) {
			self.wet = self.service.result (slot.ticket, offline);
			if (slot.submitted && !self.wet && self.misses < 16777215) {
				++self.misses;
			}
		}
		const float sample = p[In][i]; // The host may connect input and output in place.
		p[Out][i] = (self.wet ? *self.wet : slot.dry.samples)[self.offset];
		slot.dry.samples[self.offset] = std::isfinite (sample) ? sample : 0.f;
		for (unsigned n = 0; n < N; ++n) {
			slot.dry.gain[n][self.offset] = gains[n];
		}
		if (++self.offset == frames) {
			slot.ticket = self.service.submit (slot.dry, offline);
			slot.submitted = true;
			self.block = (self.block + 1) % delay_blocks;
			self.offset = 0;
		}
	}
	*p[Latency] = frames * delay_blocks;
	*p[State] = static_cast<float> (self.service.status ());
	*p[Misses] = static_cast<float> (self.misses);
}

template<unsigned N>
void
cleanup (LV2_Handle handle)
{
	delete static_cast<Instance<N>*> (handle);
}

template<unsigned N>
constexpr LV2_Descriptor
descriptor (const char* uri)
{
	static_assert (N >= 1 && N <= max_nodes);
	return {uri, instantiate<N>, connect<N>, activate<N>, run<N>, nullptr, cleanup<N>, nullptr};
}

constexpr LV2_Descriptor descriptors[] = {
	descriptor<1> ("urn:dawlab:bridge-gain"),
#ifdef BRIDGE_GROUPS
	descriptor<2> ("urn:dawlab:bridge-gain-2"),
	descriptor<4> ("urn:dawlab:bridge-gain-4"),
	descriptor<8> ("urn:dawlab:bridge-gain-8"),
#endif
};

} // namespace

LV2_SYMBOL_EXPORT const LV2_Descriptor*
lv2_descriptor (uint32_t index)
{
	return index < std::size (descriptors) ? &descriptors[index] : nullptr;
}
