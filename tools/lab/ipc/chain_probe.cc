// SPDX-License-Identifier: GPL-3.0-or-later
// Offline coordinator only. Never call process supervision from an audio callback.
#include "chain_lane.h"
#include "chain_host.h"

#include <algorithm>
#include <array>
#include <vector>

namespace {
using namespace LabIPC;
using namespace LabChains;

constexpr Layout layouts[] = {
	{"single", 1, 1, 1}, {"four_together", 1, 4, 1}, {"four_serial", 1, 4, 4},
	{"four_lanes_shared", 4, 1, 1}, {"four_lanes_separate", 4, 1, 4},
	{"two_chains_shared", 2, 4, 1}, {"two_chains_separate", 2, 4, 2}
};

struct Batch {
	Layout layout;
	Block input[limit] {}, output[limit] {};

	void fill (unsigned frames, unsigned seed)
	{
		for (unsigned lane = 0; lane < layout.lanes; ++lane) {
			auto& b = input[lane];
			b.channels = 2;
			b.frames = frames;
			b.count = 0;
			for (unsigned stage = 0; stage < layout.depth; ++stage) {
				float const gain = .5f + .25f * ((stage + seed) % 4);
				float const bias = (stage + 1 + lane * 4) / 1024.f;
				b.events[b.count++] = {0, 2 * stage, gain, {}, 0};
				b.events[b.count++] = {0, 2 * stage + 1, bias, {}, 0};
			}
			b.events[b.count++] = {frames / 2, lane, 0.f, {0x90, uint8_t (60 + lane), 95}, 3};
			for (unsigned stage = 0; stage < layout.depth; ++stage) {
				b.events[b.count++] = {frames / 2, 2 * stage, (stage + 1) / 4.f, {}, 0};
			}
			for (unsigned ch = 0; ch < 2; ++ch) {
				for (unsigned i = 0; i < frames; ++i) {
					b.audio[ch][i] = (int ((i * 13 + seed + lane * 5 + ch * 7) % 127) - 63) / 128.f;
				}
			}
		}
	}

	void verify (unsigned seed, unsigned dry = 0) const
	{
		// Independent scalar oracle. All coefficients are binary fractions.
		for (unsigned lane = 0; lane < layout.lanes; ++lane) {
			auto const& a = input[lane];
			auto const& b = output[lane];
			CHECK (b.frames == a.frames && b.channels == 2 && b.count == a.count);
			CHECK (!std::memcmp (a.events, b.events, a.count * sizeof (Event)));
			for (unsigned ch = 0; ch < 2; ++ch) {
				for (unsigned i = 0; i < a.frames; ++i) {
					float x = a.audio[ch][i];
					if (!(dry & (1u << lane))) {
						for (unsigned j = 0; j < layout.depth; ++j) {
							auto gain = i < a.frames / 2 ? (2 + (seed + j) % 4) * .25f : (j + 1) * .25f;
							x = x * gain + (ch ? -1.f : 1.f) * (1 + j + 4 * lane) / 1024.f;
						}
					}
					CHECK (!std::memcmp (&x, &b.audio[ch][i], sizeof x));
				}
			}
		}
	}
};

struct Graph : Batch {
	Host hosts[limit];

	explicit Graph (Layout l) : Batch {l}
	{
		for (unsigned i = 0; i < l.hosts; ++i) {
			hosts[i].start (l, i);
		}
	}

	~Graph ()
	{
		for (unsigned i = 0; i < layout.hosts; ++i) {
			hosts[i].stop ();
		}
	}

	void restart (unsigned index, int signal)
	{
		auto& host = hosts[index];
		auto old = host.incarnation;
		host.stop (signal);
		host.start (layout, index);
		CHECK (host.incarnation == old + 1);
		for (unsigned i = 0; i < host.page->lanes; ++i) {
			CHECK (host.client[i]->generation () == old + 1);
			CHECK (!host.client[i]->pending () && !host.page->rings[i].done.load ());
		}
	}

	Host& route (unsigned lane, unsigned round)
	{
		if (layout.serial ()) {
			return hosts[round];
		}
		return hosts[layout.hosts == 1 ? 0 : lane];
	}

	// Return a bit mask of bypassed lanes. Post all independent requests
	// before collecting. Serial topology makes one round trip per stage.
	unsigned process ()
	{
		unsigned dry = 0;
		unsigned const rounds = layout.serial () ? layout.depth : 1;
		for (unsigned round = 0; round < rounds; ++round) {
			for (unsigned lane = 0; lane < layout.lanes; ++lane) {
				if (dry & (1u << lane)) {
					continue;
				}
				auto& h = route (lane, round);
				auto& c = *h.client[layout.hosts == 1 ? lane : 0];
				if (h.pid < 0) {
					dry |= 1u << lane;
					copy_block (output[lane], input[lane]);
					continue;
				}
				CHECK (c.push (round ? output[lane] : input[lane]) == Push::Sent);
			}
			for (unsigned lane = 0; lane < layout.lanes; ++lane) {
				if (dry & (1u << lane)) {
					continue;
				}
				auto& h = route (lane, round);
				auto& c = *h.client[layout.hosts == 1 ? lane : 0];
				h.await_reply (c);
				auto const result = c.pop (output[lane]);
				if (result != Pop::Wet) {
					CHECK (result == Pop::Rejected || (result == Pop::Late && h.pid < 0));
					dry |= 1u << lane;
					// Never expose a partially processed serial prefix.
					copy_block (output[lane], input[lane]);
				}
			}
		}
		return dry;
	}
};

void
faults ()
{
	// Stage three aborts inside LADSPA run(). Check the entire chain's dry
	// fallback, in both placements, and isolation of a healthy second lane.
	for (unsigned idx : {1u, 2u, 6u}) {
		Graph g (layouts[idx]);
		g.fill (255, 7);
		CHECK (!g.process ());
		g.verify (7);
		unsigned const victim = g.layout.serial () ? 2 : 0;
		auto& h = g.hosts[victim];
		auto pid = h.pid;
		h.page->fault.store ((address (0, 2) << 8) | 1);
		g.fill (257, 9);
		CHECK (g.process () == 1 && h.pid == -1);
		g.verify (9, 1);
		g.fill (64, 10);
		CHECK (g.process () == 1);
		g.verify (10, 1);
		g.restart (victim, SIGABRT);
		g.fill (257, 9);
		CHECK (!g.process ());
		g.verify (9);
		std::fprintf (stderr, "PASS abort %s pid=%d respawn=%d epoch=%llu\n", g.layout.name, pid, h.pid,
		              (unsigned long long)h.incarnation);
	}

	// A paused process retains an in-flight block and a queued successor.
	// Retire the due block immediately. Stop discards the queued block.
	Graph g (layouts[5]);
	auto& h = g.hosts[0];
	g.fill (1024, 33);
	auto& c = *h.client[0];
	h.page->fault.store ((address (0, 1) << 8) | 2);
	CHECK (c.push (g.input[0]) == Push::Sent);
	h.wait_stopped ();
	CHECK (c.push (g.input[0]) == Push::Sent);
	CHECK (h.client[1]->push (g.input[1]) == Push::Sent);
	CHECK (c.pop (g.output[0]) == Pop::Late);
	CHECK (h.client[1]->pop (g.output[1]) == Pop::Late);
	g.verify (33, 3);
	g.restart (0, SIGKILL);
	for (unsigned lane = 0; lane < g.layout.lanes; ++lane) {
		CHECK (h.client[lane]->pop (g.output[lane]) == Pop::Empty);
	}
	g.fill (17, 34);
	CHECK (!g.process ());
	g.verify (34);
	// A bad snapshot is rejected as a unit. The next good block recovers.
	g.input[0].events[0].id = 32;
	CHECK (g.process () == 1);
	g.verify (34, 1);
	g.fill (128, 35);
	CHECK (!g.process ());
	g.verify (35);
	std::fprintf (stderr, "PASS stop while suspended, discard queue, fresh mapping, rejected control snapshot\n");
}

uint64_t
ns (Clock::time_point a, Clock::time_point b)
{
	return std::chrono::duration_cast<std::chrono::nanoseconds> (b - a).count ();
}

constexpr std::array<unsigned, 4> sizes {64, 128, 256, 1024};
struct Reference {
	uint64_t copy, dsp;
};

std::array<Reference, sizes.size ()>
baseline (Layout l, unsigned blocks)
{
	// Collect both reference paths before starting any busy-poll workers.
	Batch g {l};
	Module plugin;
	CHECK (plugin.descriptor);
	auto local = std::make_unique<Page> ();
	local->first_stage = 0;
	local->stages = l.depth;
	local->lanes = l.lanes;
	Lane direct[limit] {};
	for (unsigned i = 0; i < l.lanes; ++i) {
		CHECK (direct[i].open (*local, i, plugin.descriptor));
	}
	std::vector<uint64_t> copy (blocks), local_dsp (blocks);
	std::array<Reference, sizes.size ()> result;
	for (unsigned j = 0; j < sizes.size (); ++j) {
		unsigned const frames = sizes[j];
		for (unsigned i = 0; i < blocks + 8; ++i) {
			g.fill (frames, i);
			auto a = Clock::now ();
			for (unsigned lane = 0; lane < l.lanes; ++lane) {
				copy_block (g.output[lane], g.input[lane]);
			}
			auto b = Clock::now ();
			g.verify (i, (1u << l.lanes) - 1);
			auto d = Clock::now ();
			for (unsigned lane = 0; lane < l.lanes; ++lane) {
				copy_block (g.output[lane], g.input[lane]);
				CHECK (direct[lane].run (g.output[lane]));
			}
			auto e = Clock::now ();
			g.verify (i);
			if (i >= 8) {
				copy[i - 8] = ns (a, b);
				local_dsp[i - 8] = ns (d, e);
			}
		}

		std::sort (copy.begin (), copy.end ());
		std::sort (local_dsp.begin (), local_dsp.end ());
		auto mid = (blocks - 1) / 2;
		result[j] = {copy[mid], local_dsp[mid]};
	}
	return result;
}

void
profile (Layout l, unsigned blocks)
{
	auto ref = baseline (l, blocks);
	Graph g (l);
	for (unsigned n : {1u, 17u, 513u, 1024u, 63u, 255u}) {
		g.fill (n, n);
		CHECK (!g.process ());
		g.verify (n);
	}
	std::vector<uint64_t> ipc (blocks);
	uint64_t request = 0;
	auto workers = [&] {
		++request;
		for (unsigned h = 0; h < l.hosts; ++h) {
			g.hosts[h].page->sample_request.store (request);
		}
		auto until = Clock::now () + 2s;
		uint64_t total = 0;
		for (unsigned h = 0; h < l.hosts; ++h) {
			auto& host = g.hosts[h];
			auto& page = *host.page;
			while (page.sample_ack.load (std::memory_order_acquire) != request) {
				CHECK (!host.exited () && Clock::now () < until);
				sched_yield ();
			}
			total += page.cpu_ns.load (std::memory_order_relaxed);
		}
		return total;
	};
	for (unsigned j = 0; j < sizes.size (); ++j) {
		unsigned const frames = sizes[j];
		uint64_t cpu = 0;
		for (unsigned i = 0; i < blocks + 8; ++i) {
			if (i == 8) {
				cpu = workers ();
			}
			g.fill (frames, i);
			auto d = Clock::now ();
			unsigned bypass = g.process ();
			auto e = Clock::now ();
			CHECK (!bypass);
			g.verify (i);
			if (i >= 8) {
				ipc[i - 8] = ns (d, e);
			}
		}
		auto end_cpu = workers ();
		CHECK (end_cpu > cpu);
		cpu = end_cpu - cpu;
		std::sort (ipc.begin (), ipc.end ());
		auto pct = [blocks] (unsigned p) { return (blocks * p + 99) / 100 - 1; };
		std::printf ("%s,%u,%u,%u,%u,%u,%zu,%llu,%llu,%llu,%llu,%llu,%llu\n",
		             l.name, l.lanes, l.depth, l.hosts, frames, blocks, sizeof (Page) * l.hosts,
		             (unsigned long long)ref[j].copy, (unsigned long long)ref[j].dsp,
		             (unsigned long long)ipc[pct (50)],
		             (unsigned long long)ipc[pct (95)], (unsigned long long)ipc[pct (99)],
		             (unsigned long long)(cpu / blocks));
	}
}
} // namespace

int main (int argc, char** argv)
{
	CHECK (argc == 2);
	char* end = nullptr;
	auto blocks = std::strtoul (argv[1], &end, 10);
	CHECK (blocks > 0 && blocks <= 1000000 && !*end);
	faults ();
	std::puts ("layout,chains,plugins_per_chain,hosts,frames,blocks,mapped_bytes,copy_p50_ns,local_dsp_p50_ns,batch_p50_ns,batch_p95_ns,batch_p99_ns,worker_cpu_mean_ns");
	for (auto layout : layouts) {
		profile (layout, blocks);
	}
	int status;
	CHECK (waitpid (-1, &status, WNOHANG) == -1 && errno == ECHILD);
	std::fprintf (stderr, "PASS all chains bit exact, all normal cleanups and child exits confirmed\n");
}
