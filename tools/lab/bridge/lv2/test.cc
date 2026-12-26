// SPDX-License-Identifier: GPL-3.0-or-later
#include "ace.h"
#include "offline.h"
#include <lilv/lilv.h>
#include <lv2/atom/atom.h>
#include <lv2/buf-size/buf-size.h>
#include <lv2/options/options.h>
#include <lv2/state/state.h>
#include <lv2/urid/urid.h>
#include <cstring>
#include <algorithm>
#include <array>
#include <cerrno>
#include <chrono>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <filesystem>
#include <fstream>
#include <set>
#include <string>
extern "C" {
#include <sys/pidfd.h>
}
#include <sys/wait.h>
#include <thread>
#include <unistd.h>
#include <vector>

namespace {
using namespace Ace;
using namespace std::chrono_literals;
using Clock = std::chrono::steady_clock;
constexpr const char* symbols[] = {"att", "rel", "kn", "rat", "thr", "mak", "gr", "inlevel", "outlevel",
                                  "sidech", "enable", "in_1", "in_2", "sidechain_in", "out_1", "out_2"};
#define CHECK(x) do { if (!(x)) { std::fprintf (stderr, "%d failed: %s\n", __LINE__, #x); std::exit (1); } } while (0)

std::set<int>
children ()
{
	std::set<int> ids;
	for (const auto& t : std::filesystem::directory_iterator ("/proc/self/task")) {
		std::ifstream f (t.path () / "children");
		int id;
		while (f >> id) {
			CHECK (id > 1 && id != getpid ());
			ids.insert (id);
		}
	}
	return ids;
}

bool
ace_loaded ()
{
	std::ifstream maps ("/proc/self/maps");
	CHECK (maps);
	std::string line;
	while (std::getline (maps, line)) {
		if (line.find ("a-comp.so") != std::string::npos || line.find ("memfd:d6-ace") != std::string::npos) {
			return true;
		}
	}
	return false;
}

struct World {
	LilvWorld* world = lilv_world_new ();
	const LilvPlugin* plugin;
	bool isolated;

	explicit World (bool isolated) : isolated (isolated)
	{
		const auto directory = std::filesystem::canonical ("/proc/self/exe").parent_path ();
		CHECK (directory == std::filesystem::current_path ());
		const auto bundle = directory.string () +
		                    (isolated ? "/isolated.lv2/" : "/a-comp.lv2/");
		auto path = lilv_new_file_uri (world, nullptr, bundle.c_str ());
		lilv_world_load_bundle (world, path);
		auto name = lilv_new_uri (world, isolated ? adapter : uri);
		plugin = lilv_plugins_get_by_uri (lilv_world_get_all_plugins (world), name);
		CHECK (plugin && lilv_plugin_verify (plugin));
		CHECK (lilv_plugin_get_num_ports (plugin) == (isolated ? Count : Freewheel));
		CHECK (bool (lilv_plugin_has_latency (plugin)) == isolated);
		CHECK (!isolated || lilv_plugin_get_latency_port_index (plugin) == Latency);
		auto required = lilv_plugin_get_required_features (plugin);
		CHECK (!required || !lilv_nodes_size (required));
		lilv_nodes_free (required);
		auto input = lilv_new_uri (world, LV2_CORE__InputPort);
		auto output = lilv_new_uri (world, LV2_CORE__OutputPort);
		auto audio = lilv_new_uri (world, LV2_CORE__AudioPort);
		auto control = lilv_new_uri (world, LV2_CORE__ControlPort);
		for (unsigned p = 0; p < std::size (symbols); ++p) {
			auto port = lilv_plugin_get_port_by_index (plugin, p);
			CHECK (port && !std::strcmp (lilv_node_as_string (lilv_port_get_symbol (plugin, port)), symbols[p]));
			CHECK (lilv_port_is_a (plugin, port, p >= Left ? audio : control));
			const bool is_out = (p >= Reduction && p <= OutLevel) || p >= OutLeft;
			CHECK (lilv_port_is_a (plugin, port, is_out ? output : input));
		}
		for (auto n : {input, output, audio, control, name, path}) {
			lilv_node_free (n);
		}
	}
	~World () { lilv_world_free (world); }
};

struct Effect {
	const bool isolated;
	LilvInstance* instance;
	float ports[Count] {};

	const unsigned expected_delay;

	Effect (World& w, unsigned rate, bool missing = false,
	        const LV2_Feature* const* features = nullptr, unsigned expected = latency)
		: isolated (w.isolated), expected_delay (expected)
	{
		instance = lilv_plugin_instantiate (w.plugin, rate, features);
		CHECK (instance);
		CHECK (!lilv_instance_get_extension_data (instance, LV2_STATE__interface));
		for (unsigned p = 0; p < (isolated ? Count : Freewheel); ++p) {
			lilv_instance_connect_port (instance, p, &ports[p]);
		}
		for (unsigned k = 0; k < std::size (knobs); ++k) {
			ports[knobs[k]] = defaults[k];
		}
		ports[Freewheel] = 1;
		lilv_instance_activate (instance);
		if (isolated) {
			tick ();
			CHECK (ports[State] == (missing ? 5 : 1) && ports[Latency] == expected_delay && ports[Misses] == 0);
		}
		CHECK (ace_loaded () != isolated);
		CHECK (children ().size () == unsigned (isolated && !missing));
	}

	~Effect ()
	{
		lilv_instance_deactivate (instance);
		lilv_instance_free (instance);
	}

	void tick () { lilv_instance_run (instance, 0); }

	void wait (unsigned code)
	{
		const auto end = Clock::now () + 2s;
		do {
			tick ();
			if (ports[State] == code) {
				return;
			}
			std::this_thread::sleep_for (1ms);
		} while (Clock::now () < end);
		CHECK (false);
	}
};

// The same deterministic stereo stimulus and automation are rendered by
// two separate driver processes. No test DSP substitutes for the plugin.
struct Buffers {
	std::array<std::vector<float>, 5> channel;
	std::vector<float> meters;

	Buffers (unsigned n, bool silent)
	{
		for (auto& c : channel) {
			c.resize (n + latency);
		}
		for (unsigned i = 0; i < n; ++i) {
			if (!silent) {
				channel[0][i] = i == 0 ? .75f : float (.41 * std::sin (i * .043) + .09 * std::sin (i * .091));
				channel[1][i] = i == 0 ? -.25f : float (.19 * std::cos (i * .067) - .08 * std::sin (i * .033));
			}
			channel[2][i] = i % 1451 < 410 ? .875f : -.01f;
		}
	}

	void run (Effect& e, unsigned offset, unsigned n, bool inplace = false)
	{
		for (unsigned c = 0; c < channel.size (); ++c) {
			const auto audio = inplace && c >= 3 ? c - 3 : c;
			CHECK (offset + n <= channel[audio].size ());
			lilv_instance_connect_port (e.instance, Left + c, &channel[audio][offset]);
		}
		lilv_instance_run (e.instance, n);
		if (inplace) {
			for (unsigned c = 0; c < 2; ++c) {
				std::copy_n (&channel[c][offset], n, &channel[3 + c][offset]);
			}
		}
		if (e.isolated) {
			CHECK (e.ports[Latency] == e.expected_delay);
		}
	}

	void write (const std::string& path, unsigned n)
	{
		std::ofstream out (path + ".f32", std::ios::binary);
		for (unsigned i = 0; i < n; ++i) {
			for (unsigned c : {3, 4}) {
				CHECK (std::isfinite (channel[c][i]));
				out.write (reinterpret_cast<const char*> (&channel[c][i]), sizeof (float));
			}
		}
		out.close ();
		CHECK (out);
		if (!meters.empty ()) {
			std::ofstream m (path + ".meters", std::ios::binary);
			m.write (reinterpret_cast<const char*> (meters.data ()), meters.size () * sizeof (float));
			m.close ();
			CHECK (m);
		}
	}
};

// Check actual dry alignment, not just the value on the latency port.
void
nominal_period (World& world, int32_t n, unsigned expected, bool malformed = false)
{
	LV2_URID_Map map {nullptr, [] (LV2_URID_Map_Handle, const char* uri) -> LV2_URID {
		if (!std::strcmp (uri, LV2_BUF_SIZE__nominalBlockLength)) { return 1; }
		if (!std::strcmp (uri, LV2_ATOM__Int)) { return 2; }
		return 0;
	}};
	LV2_Options_Option options[] = {
		{LV2_OPTIONS_INSTANCE, 0, 1, malformed ? 1u : 4u, 2, &n}, {}
	};
	const LV2_Feature urid {LV2_URID__map, &map};
	const LV2_Feature opts {LV2_OPTIONS__options, options};
	const LV2_Feature* features[] = {&opts, &urid, nullptr};
	Effect e (world, 48000, false, features, expected);
	e.ports[Enable] = 0;
	Buffers b (4096, false);
	b.run (e, 0, 4096);
	CHECK (e.ports[Misses] == 0 && e.ports[State] == 1);
	for (unsigned c : {0, 1}) {
		for (unsigned i = 0; i < 4096; ++i) {
			CHECK (b.channel[c + 3][i] == (i < expected ? 0.f : b.channel[c][i - expected]));
		}
	}
}

void
settings (Effect& e, const std::string& profile, unsigned index)
{
	const float base[] = {8.5f, 195.f, 1.5f, 4.5f, -21.75f, 1.25f, 1.f, 1.f};
	for (unsigned k = 0; k < std::size (knobs); ++k) {
		e.ports[knobs[k]] = base[k];
	}
	if (profile == "linked") {
		e.ports[Sidechain] = 0;
	} else if (profile == "mixed" || profile == "variable") {
		e.ports[Attack] = .25f + 3.f * (index % 10);
		e.ports[Release] = 15.75f + 21.f * (index % 7);
		e.ports[Knee] = .5f * (index % 9);
		e.ports[Ratio] = 1.25f + (index % 8);
		e.ports[Threshold] = -36.5f + 2.5f * (index % 11);
		e.ports[Makeup] = .75f * (index % 6);
		e.ports[Sidechain] = index % 2;
		e.ports[Enable] = index % 5 != 3;
	}
}

constexpr unsigned history = 12 * frames;
constexpr unsigned steady = 36 * frames;
constexpr unsigned irregular = 14017;
constexpr unsigned small[] = {64, 120, 128, 160, 240};
constexpr unsigned sizes[] = {1, 7, 31, 64, 120, 128, 255, 256, 512, 1024, 239, 17};

// Replay the entire known source after restart. ACE has no LV2 State
// interface for its live detector. The cold suffix is a negative control.
void
render (Effect& e, const std::string& name, const std::string& profile, bool split, bool restart = false)
{
	const bool mixed = profile == "mixed";
	const unsigned n = mixed ? irregular : steady;
	const unsigned begin = profile == "cold" ? history : 0;
	Buffers b (n, profile == "keyonly");
	const unsigned until = n + (e.isolated ? latency : 0);
	const float previous = e.ports[Misses];
	unsigned index = 0;
	for (unsigned i = begin; i < until; ++index) {
		const auto count = mixed ? sizes[index % std::size (sizes)] :
		                   profile == "variable" ? small[index % std::size (small)] :
		                   profile == "sustained" ? 1024u : frames;
		const unsigned end = std::min (i + count, i < n ? n : until);
		// In the restart case the host keeps all eight controls connected.
		if (!restart) {
			settings (e, profile, index);
		}
		while (i < end) {
			const auto len = split ? std::min (frames - i % frames, end - i) : end - i;
			if (e.isolated && !e.ports[Freewheel]) {
				std::this_thread::sleep_for (8ms);
			}
			b.run (e, i, len, mixed && (index & 1));
			i += len;
			if (profile == "keyonly" || profile == "external" || profile == "linked") {
				b.meters.insert (b.meters.end (), e.ports + Reduction, e.ports + OutLevel + 1);
			}
			if (e.isolated) {
				CHECK (e.ports[State] == 1 && e.ports[Misses] == previous + (restart ? std::min (i / frames, delay) : 0));
			}
		}
	}
	b.write (name, until);
}

const D6_OfflineInterface&
offline (const Effect& e)
{
	const auto api = static_cast<const D6_OfflineInterface*> (
	    lilv_instance_get_extension_data (e.instance, D6_ACE_OFFLINE_URI));
	CHECK (api && api->read && api->reset);
	return *api;
}

D6_OfflineReport report (const Effect& e)
{
	D6_OfflineReport r {};
	offline (e).read (lilv_instance_get_handle (e.instance), &r);
	return r;
}

void
offline_deadline (World& world)
{
	Effect e (world, 48000);
	Buffers b (4000, false);
	b.run (e, 0, 1049); // one split LV2 call: 1024 + 25, 17 + 1 exchanges
	auto r = report (e);
	CHECK (r.blocks == 2 && r.confirmed == 2 && r.frames == 1049 &&
	       r.confirmed_frames == 1049 && !r.reason && !r.first_block);
	const auto ids = children ();
	CHECK (ids.size () == 1);
	const int fd = pidfd_open (*ids.begin (), 0);
	CHECK (fd >= 0 && pidfd_send_signal (fd, SIGSTOP, nullptr, 0) == 0);
	close (fd);
	b.run (e, 1049, 7);
	r = report (e);
	// The seven failed samples are still in the delay line. Waiting
	// for a dry meter increment would publish an apparently good file.
	CHECK (r.first_block == 3 && r.first_frame == 1049 && r.first_size == 7 &&
	       r.packet == 19 && r.reason == D6_TIMEOUT && e.ports[Misses] == 0);
	e.wait (3);
	e.ports[Restart] = 1;
	e.tick ();
	e.ports[Restart] = 0;
	e.wait (1);
	lilv_instance_deactivate (e.instance);
	lilv_instance_activate (e.instance);
	b.run (e, 1056, 32);
	r = report (e);
	CHECK (r.blocks == 4 && r.confirmed == 3 && r.first_block == 3 &&
	       r.reason == D6_TIMEOUT && r.packet == 19);
	offline (e).reset (lilv_instance_get_handle (e.instance));
	b.run (e, 1088, 64);
	r = report (e);
	CHECK (r.blocks == 1 && r.frames == 64 && r.confirmed == 1 && !r.first_block && !r.reason);
	std::puts ("PASS sticky freewheel timeout block=3 frame=1049 size=7 packet=19 before dry meter");
}

void
missing_worker (World& w)
{
	Effect e (w, 48000, true);
	settings (e, "external", 0);
	Buffers b (history, false);
	for (unsigned i = 0; i < history + latency; i += frames) {
		b.run (e, i, frames);
	}
	CHECK (e.ports[State] == 5 && e.ports[Misses] == history / frames);
	const auto r = report (e);
	CHECK (r.reason == D6_START_FAILED && r.first_block == 1 && !r.first_frame && !r.packet &&
	       !r.confirmed && r.first_size == frames && r.frames == history + latency);
	for (unsigned c : {0, 1}) {
		for (unsigned i = 0; i < history + latency; ++i) {
			CHECK (b.channel[c + 3][i] == (i < latency ? 0.f : b.channel[c][i - latency]));
		}
	}
	CHECK (!ace_loaded () && children ().empty ());
	std::puts ("PASS no executable, delayed dry stereo, no in-process ACE fallback");
}

void
fault (World& w, bool timeout)
{
	Effect e (w, 48000);
	settings (e, "external", 0);
	Buffers warm (history, false);
	for (unsigned i = 0; i < history; i += frames) {
		warm.run (e, i, frames);
	}
	CHECK (e.ports[Misses] == 0 && e.ports[Reduction] > 0);
	const auto ids = children ();
	CHECK (ids.size () == 1);
	const int pid = *ids.begin ();
	const int fd = pidfd_open (pid, 0);
	CHECK (fd >= 0);
	const auto start = Clock::now ();
	CHECK (pidfd_send_signal (fd, timeout ? SIGSTOP : SIGKILL, nullptr, 0) == 0);
	close (fd);
	e.ports[Freewheel] = 0;
	Buffers dry (history, true);
	std::fill_n (dry.channel[0].begin (), history, .375f);
	std::fill_n (dry.channel[1].begin (), history, -.25f);
	Clock::duration longest {};
	for (unsigned i = 0; i < history; i += frames) {
		const auto before = Clock::now ();
		dry.run (e, i, frames);
		longest = std::max (longest, Clock::now () - before);
	}
	CHECK (longest < 100ms);
	for (unsigned i = latency; i < history; ++i) {
		CHECK (dry.channel[3][i] == .375f && dry.channel[4][i] == -.25f);
	}
	e.wait (timeout ? 3 : 2);
	CHECK (children ().empty () && e.ports[Misses] >= (history - latency) / frames);
	if (timeout) {
		CHECK (Clock::now () - start >= 190ms);
	}
	e.ports[Restart] = 1;
	e.tick ();
	e.ports[Restart] = 0;
	e.wait (1);
	auto now = children ();
	CHECK (now.size () == 1 && !now.count (pid));
	CHECK (report (e).blocks == history / frames && report (e).reason == D6_OK);
	offline (e).reset (lilv_instance_get_handle (e.instance));
	e.ports[Freewheel] = 1;
	render (e, timeout ? "timeout" : "crash", "external", false, true);
	// A live fallback was still pending when freewheel began. Even
	// perfect new replies cannot make that first output valid.
	const auto r = report (e);
	CHECK (r.reason == D6_PRIOR_DRY && r.first_block == 1 && !r.first_frame &&
	       r.first_size == frames && !r.packet && r.confirmed + delay == r.blocks);
	std::printf ("PASS %s PID %d -> %d, live max %.3f ms, %.0f dry blocks\n",
	             timeout ? "stop/timeout" : "kill", pid, *now.begin (),
	             std::chrono::duration<double, std::milli> (longest).count (), e.ports[Misses]);
}

} // namespace

int main (int argc, char** argv)
{
	CHECK (argc == 2);
	const std::string mode (argv[1]);
	CHECK (mode == "direct" || mode == "isolated" || mode == "fault" || mode == "missing");
	World world (mode != "direct");
	if (mode == "missing") {
		missing_worker (world);
	} else if (mode == "fault") {
		offline_deadline (world);
		fault (world, true);
		fault (world, false);
	} else {
		for (unsigned rate : {44100, 48000}) {
			for (const std::string profile : {"mixed", "linked", "external", "keyonly", "sustained"}) {
				const std::string name = std::to_string (rate) + "-" + profile;
				Effect e (world, rate);
				render (e, mode + "-" + name, profile, false);
				if (!world.isolated && (profile == "mixed" || profile == "sustained")) {
					Effect fragmented (world, rate);
					render (fragmented, "split-" + name, profile, true);
				}
			}
		}
		{
			Effect variable (world, 48000);
			variable.ports[Freewheel] = 0;
			render (variable, mode + "-variable", "variable", false);
		}
		if (world.isolated) {
			nominal_period (world, 128, 480);
			nominal_period (world, 256, 512);
			nominal_period (world, 512, 1024);
			nominal_period (world, 1024, 2048);
			nominal_period (world, 8192, 2048);
			nominal_period (world, -1, 480);
			nominal_period (world, 1024, 480, true);
			std::puts ("PASS nominal block options: latency and stereo bypass PCM");
			Effect live (world, 48000);
			live.ports[Freewheel] = 0;
			render (live, "live", "external", false);
			CHECK (!report (live).blocks);
			lilv_instance_deactivate (live.instance);
			lilv_instance_activate (live.instance);
			live.ports[Freewheel] = 1;
			render (live, "reactivated", "external", false);
		} else {
			Effect cold (world, 48000);
			render (cold, "cold", "cold", false);
		}
		std::printf ("PASS %s ACE in caller=%d, latency port=%s\n", mode.c_str (),
		             int (!world.isolated), world.isolated ? "480" : "absent");
	}
	CHECK (children ().empty () && waitpid (-1, nullptr, WNOHANG) == -1 && errno == ECHILD);
}
