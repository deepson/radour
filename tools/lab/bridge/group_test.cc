// SPDX-License-Identifier: GPL-3.0-or-later
// Private Lilv client and non-realtime benchmark driver for the pipe bridge.
#include "process.h"
#include <lilv/lilv.h>

#include <algorithm>
#include <cerrno>
#include <chrono>
#include <csignal>
#include <cstdio>
#include <cstdlib>
#include <filesystem>
#include <fstream>
#include <memory>
#include <set>
#include <sys/wait.h>
#include <thread>
#include <unistd.h>
#include <vector>

namespace {

using namespace Bridge;
using namespace std::chrono_literals;
using Clock = std::chrono::steady_clock;
using Ns = std::chrono::nanoseconds;

constexpr int rate = 48000;
constexpr int block = frames;
constexpr int delay = 1024 / block;
constexpr int warmup = 8;

#define CHECK(test) do { if (!(test)) { std::fprintf (stderr, "%d: failed %s\n", __LINE__, #test); std::exit (1); } } while (0)

Ns
duration (int packets)
{
	return Ns (int64_t (packets) * block * 1000000000 / rate);
}

// Enumerate only children of the benchmark's own threads.
std::set<int>
children ()
{
	std::set<int> ids;
	for (const auto& entry : std::filesystem::directory_iterator ("/proc/self/task")) {
		std::ifstream file (entry.path () / "children");
		int id;
		while (file >> id) {
			CHECK (id > 1 && id != getpid ());
			ids.insert (id);
		}
	}
	return ids;
}

struct World {
	LilvWorld* world = lilv_world_new ();
	explicit World (const std::string& path)
	{
		auto uri = lilv_new_file_uri (world, nullptr, path.c_str ());
		lilv_world_load_bundle (world, uri);
		lilv_node_free (uri);
	}
	~World () { lilv_world_free (world); }
};

struct Plugin {
	LilvInstance* instance;
	float ports[8 + max_nodes - 1] {};

	Plugin (World& world, unsigned nodes, bool offline)
	{
		std::string name = "urn:dawlab:bridge-gain";
		if (nodes > 1) {
			name += "-" + std::to_string (nodes);
		}
		auto uri = lilv_new_uri (world.world, name.c_str ());
		auto plugin = lilv_plugins_get_by_uri (lilv_world_get_all_plugins (world.world), uri);
		lilv_node_free (uri);
		CHECK (plugin && lilv_plugin_verify (plugin));
		CHECK (lilv_plugin_get_num_ports (plugin) == nodes + 7);
		CHECK (lilv_plugin_has_latency (plugin) && lilv_plugin_get_latency_port_index (plugin) == 5);
		instance = lilv_plugin_instantiate (plugin, rate, nullptr);
		CHECK (instance);
		for (unsigned i = 2; i < nodes + 7; ++i) {
			lilv_instance_connect_port (instance, i, &ports[i]);
		}
		ports[3] = offline;
		lilv_instance_activate (instance);
		tick ();
		CHECK (ports[6] == 1 && ports[5] == delay * block);
	}

	~Plugin ()
	{
		lilv_instance_deactivate (instance);
		lilv_instance_free (instance);
	}

	float& gain (unsigned index) { return ports[index ? 7 + index : 2]; }

	void run (float* pcm, unsigned count)
	{
		lilv_instance_connect_port (instance, 0, pcm);
		lilv_instance_connect_port (instance, 1, pcm);
		lilv_instance_run (instance, count);
	}

	void tick ()
	{
		float zero = 0;
		run (&zero, 0);
	}

	void expect (float status)
	{
		const auto end = Clock::now () + 2s;
		do {
			tick ();
			if (ports[6] == status) {
				return;
			}
			std::this_thread::sleep_for (1ms);
		} while (Clock::now () < end);
		CHECK (false);
	}
};

Audio
source (int packet)
{
	Audio data {};
	if (packet >= 0) {
		for (int i = 0; i < block; ++i) {
			data[i] = float (1 + (packet * 37 + i * 19) % 509) / (i & 1 ? -2048.f : 2048.f);
		}
	}
	return data;
}

// Different non-dyadic settings expose shortcuts such as combining the gains
// before multiplication. Negative packet numbers denote pipeline preroll.
float
control (int node, int packet, int part)
{
	return .73f + .013f * ((std::max (0, packet) * 7 + node * 11 + part * 3) % 27);
}

Audio
reference (int count, int packet, bool split)
{
	Audio data = source (packet);
	for (int i = 0; i < block; ++i) {
		const int part = !split || i == 0 ? 0 : i < 127 ? 1 : i < 255 ? 2 : 3;
		for (int n = 0; n < count; ++n) {
			data[i] *= control (n, packet, part);
		}
	}
	return data;
}

struct Chain {
	std::vector<std::unique_ptr<Plugin>> plugins;
	const int width;
	const int latency;

	Chain (World& world, int nodes, int hosts, bool offline)
		: width (nodes / hosts)
		, latency (hosts * delay)
	{
		for (int h = 0; h < hosts; ++h) {
			plugins.emplace_back (std::make_unique<Plugin> (world, width, offline));
		}
		CHECK (int (children ().size ()) == hosts);
	}

	void run (int packet, Audio& pcm, bool split)
	{
		const int edges[] = {0, 1, 127, 255, block};
		for (int h = 0; h < int (plugins.size ()); ++h) {
			auto& p = *plugins[h];
			for (int part = 0; part < (split ? 4 : 1); ++part) {
				// The separate instances see the same source later. Shift
				// their automation by the actual upstream delay.
				for (int j = 0; j < width; ++j) {
					p.gain (j) = control (h * width + j, packet - h * delay, part);
				}
				p.run (&pcm[edges[part]], split ? edges[part + 1] - edges[part] : block);
				CHECK (p.ports[6] == 1 && p.ports[5] == delay * block);
			}
		}
	}

	unsigned misses () const
	{
		unsigned sum = 0;
		for (const auto& p : plugins) {
			sum += unsigned (p->ports[7]);
		}
		return sum;
	}
};

void
verify (World& world)
{
	for (int n : {1, 2, 4, 8}) {
		for (int hosts : {1, n}) {
			Chain chain (world, n, hosts, true);
			for (int i = 0; i < 41 + chain.latency; ++i) {
				Audio pcm = source (i);
				chain.run (i, pcm, true);
				CHECK (pcm == reference (n, i - chain.latency, true));
			}
			CHECK (!chain.misses ());
		}
		CHECK (children ().empty ());
		std::printf ("PASS %d nodes, 41 blocks, control edges 0/1/127/255, delay %d vs %d\n",
		             n, delay * block, n * delay * block);
	}
}

// A separate test build of gain.so aborts only in node 2 at gain 0.125.
void
fault (World& world)
{
	Plugin healthy (world, 4, true);
	auto survivor = children ();
	CHECK (survivor.size () == 1);
	Plugin broken (world, 4, true);
	CHECK (children ().size () == 2);
	const float settings[] = {.75f, .125f, 1.5f, .5f};
	for (int n = 0; n < 4; ++n) {
		broken.gain (n) = settings[n];
		healthy.gain (n) = n == 1 ? .5f : 1.f;
	}
	for (int i = 0; i < 3 * delay; ++i) {
		if (i == delay) {
			broken.expect (2);
			CHECK (children () == survivor);
			// Edit just the failing control while disconnected. No other
			// controls are rewritten across the restart.
			broken.gain (1) = .375f;
			broken.ports[4] = 1;
			broken.tick ();
			broken.ports[4] = 0;
			broken.expect (1);
			CHECK (children ().size () == 2 && children ().count (*survivor.begin ()));
		}
		Audio a = source (i);
		Audio b = a;
		broken.run (a.data (), block);
		healthy.run (b.data (), block);
		const auto in = source (i - delay);
		for (int j = 0; j < block; ++j) {
			CHECK (b[j] == in[j] * .5f);
			CHECK (a[j] == (i < 2 * delay ? in[j] : in[j] * .75f * .375f * 1.5f * .5f));
		}
	}
	CHECK (broken.ports[7] == delay && healthy.ports[7] == 0 && healthy.ports[6] == 1);
	std::puts ("PASS node 2 abort: group dry, other PID and PCM intact, changed control and recovery");
}

// Counters sampled outside the callback. RSS is a snapshot, shared mappings
// can occur in multiple processes. No change to child dumpability is needed.
int64_t
cpu_ns (int pid)
{
	clockid_t id;
	timespec ts;
	CHECK (!clock_getcpuclockid (pid, &id) && !clock_gettime (id, &ts));
	return int64_t (ts.tv_sec) * 1000000000 + ts.tv_nsec;
}

int64_t
rss_kib (int pid)
{
	std::ifstream status ("/proc/" + std::to_string (pid) + "/status");
	std::string key;
	while (status >> key) {
		if (key == "VmRSS:") {
			int64_t value = 0;
			status >> value;
			CHECK (value > 0);
			return value;
		}
	}
	CHECK (false);
}

struct Sample {
	int64_t full_ns = 0;
	int64_t call_ns = 0;
	int64_t late_ns = 0;
	unsigned dry = 0;
	bool mismatch = false;
};

struct Meter {
	const std::set<int> ids = children ();
	Clock::time_point start;
	int64_t parent = 0;
	int64_t workers = 0;

	void begin ()
	{
		for (int id : ids) {
			workers -= cpu_ns (id);
		}
		parent = cpu_ns (getpid ());
		start = Clock::now ();
	}

	void report (const std::vector<Sample>& samples)
	{
		const auto elapsed = std::chrono::duration_cast<Ns> (Clock::now () - start).count ();
		parent = cpu_ns (getpid ()) - parent;
		for (int id : ids) {
			workers += cpu_ns (id);
		}
		CHECK (ids == children ());
		int64_t rss = 0;
		for (int id : ids) {
			rss += rss_kib (id);
		}
		std::printf ("%ld,%ld,%ld,%ld,%ld\n", long (elapsed), long (parent), long (workers),
		             long (rss_kib (getpid ())), long (rss));
		for (const auto& s : samples) {
			std::printf ("%ld,%ld,%ld,%u,%d\n", long (s.full_ns), long (s.call_ns), long (s.late_ns),
			             s.dry, int (s.mismatch));
		}
	}
};

// Service-thread cost of the entire serial path. One outstanding block,
// from the first encode through the last decode. No audio thread waits here.
void
roundtrip (const std::string& path, int nodes, int hosts, int count)
{
	std::signal (SIGPIPE, SIG_IGN); // This driver is its own process.
	std::vector<std::unique_ptr<Process>> chain;
	for (int i = 0; i < hosts; ++i) {
		chain.emplace_back (std::make_unique<Process> (path, rate, nodes / hosts));
		CHECK (chain.back ()->start () == Status::Running);
	}
	Meter meter;
	CHECK (int (meter.ids.size ()) == hosts);
	std::vector<Sample> samples (count);
	std::array<Audio, max_nodes> gains;
	for (int i = 0; i < warmup + count; ++i) {
		if (i == warmup) {
			meter.begin ();
		}
		auto pcm = source (i);
		for (int n = 0; n < nodes; ++n) {
			gains[n].fill (control (n, i, 0));
		}
		const auto start = Clock::now ();
		for (int h = 0; h < hosts; ++h) {
			CHECK (chain[h]->run (i + 1, pcm, &gains[h * (nodes / hosts)], pcm) == Status::Running);
		}
		const auto ns = std::chrono::duration_cast<Ns> (Clock::now () - start).count ();
		CHECK (pcm == reference (nodes, i, false));
		if (i >= warmup) {
			auto& sample = samples[i - warmup];
			sample.full_ns = sample.call_ns = ns;
			sample.late_ns = std::max<int64_t> (0, ns - duration (1).count ());
		}
	}
	meter.report (samples);
}

// Drive real LV2 instances every 256/48000 s. Index counters by the original
// source packet, including exhaustion of a queue in an intermediate host.
void
paced (World& world, int nodes, int hosts, int count)
{
	Chain chain (world, nodes, hosts, false);
	Meter meter;
	std::vector<Sample> samples (count);
	std::array<unsigned, max_nodes> previous {};
	std::array<Clock::time_point, max_nodes * delay + 1> starts {};
	const auto origin = Clock::now ();
	for (int i = 0; i < warmup + count + chain.latency; ++i) {
		const int out = i - chain.latency - warmup;
		Audio pcm = source (i);
		std::this_thread::sleep_until (origin + duration (i));
		const auto start = Clock::now ();
		starts[i % starts.size ()] = start;
		chain.run (i, pcm, false);
		const auto end = Clock::now ();
		for (int h = 0; h < hosts; ++h) {
			const auto misses = unsigned (chain.plugins[h]->ports[7]);
			const int packet = i - (h + 1) * delay - warmup;
			if (packet >= 0 && packet < count) {
				samples[packet].dry += misses - previous[h];
			}
			previous[h] = misses;
		}
		if (out == -1) {
			// Include one full period of service-thread work per
			// measured output, including the first one.
			meter.begin ();
		}
		if (out >= 0) {
			auto& s = samples[out];
			const auto first = starts[(i - chain.latency) % starts.size ()];
			s.full_ns = std::chrono::duration_cast<Ns> (end - first).count ();
			s.call_ns = std::chrono::duration_cast<Ns> (end - start).count ();
			const auto late = std::chrono::duration_cast<Ns> (end - origin - duration (i + 1));
			s.late_ns = std::max<int64_t> (0, late.count ());
			s.mismatch = pcm != reference (nodes, i - chain.latency, false);
			CHECK (!s.mismatch || s.dry);
		}
	}
	meter.report (samples);
}

} // namespace

int
main (int argc, char** argv)
{
	CHECK (argc == 3 || argc == 6);
	const std::string path = std::string (argv[1]) + "/";
	const std::string mode (argv[2]);
	if (argc == 3) {
		World world (path);
		if (mode == "verify") {
			verify (world);
		} else {
			CHECK (mode == "fault");
			fault (world);
		}
	} else {
		const int n = std::atoi (argv[3]);
		const int hosts = std::atoi (argv[4]);
		const int count = std::atoi (argv[5]);
		CHECK ((n == 1 || n == 2 || n == 4 || n == 8) && (hosts == 1 || hosts == n));
		CHECK (count >= 8 && count <= 1000000);
		if (mode == "roundtrip") {
			roundtrip (path, n, hosts, count);
		} else {
			CHECK (mode == "paced");
			World world (path);
			paced (world, n, hosts, count);
		}
	}
	CHECK (waitpid (-1, nullptr, WNOHANG) == -1 && errno == ECHILD);
}
