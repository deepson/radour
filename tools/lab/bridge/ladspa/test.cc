// SPDX-License-Identifier: GPL-3.0-or-later
#include <lilv/lilv.h>
#include <lv2/atom/atom.h>
#include <lv2/state/state.h>
#include <lv2/urid/urid.h>
#include <algorithm>
#include <array>
#include <cerrno>
#include <chrono>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <deque>
#include <filesystem>
#include <fstream>
#include <set>
#include <string>
#include <sys/wait.h>
#include <thread>
#include <vector>

namespace {
using namespace std::chrono_literals;
using Clock = std::chrono::steady_clock;
constexpr unsigned block = 255, latency = 1020;
constexpr char uri[] = "urn:dawlab:isolated-peak-compressor";
using Audio = std::array<float, block>;
#define CHECK(x) do { if (!(x)) { std::fprintf (stderr, "%d failed: %s\n", __LINE__, #x); std::exit (1); } } while (0)

std::set<int>
children ()
{
	std::set<int> ids;
	for (const auto& t : std::filesystem::directory_iterator ("/proc/self/task")) {
		std::ifstream f (t.path () / "children");
		int id;
		while (f >> id) {
			ids.insert (id);
		}
	}
	return ids;
}

// Keep the test URIDs stable and also support the auxiliary terms used
// by Lilv's Turtle serialiser. Only the test's main thread accesses these.
std::deque<std::string> terms (18);

uint32_t
map_uri (LV2_URID_Map_Handle, const char* name)
{
	const auto found = std::find (terms.begin (), terms.end (), name);
	if (found != terms.end ()) {
		return found - terms.begin ();
	}
	terms.emplace_back (name);
	return terms.size () - 1;
}

const char*
unmap_uri (LV2_URID_Unmap_Handle, uint32_t id)
{
	return id < terms.size () && !terms[id].empty () ? terms[id].c_str () : nullptr;
}

struct Snapshot {
	float value = 0;
	size_t bytes = sizeof (float);
	uint32_t kind = 17;
	uint32_t flags = LV2_STATE_IS_POD | LV2_STATE_IS_PORTABLE;

	static LV2_State_Status store (void* ctx, uint32_t key, const void* data, size_t size, uint32_t type, uint32_t flags)
	{
		auto& s = *static_cast<Snapshot*> (ctx);
		CHECK (key == 9 && size == s.bytes && type == s.kind && flags == s.flags);
		std::memcpy (&s.value, data, size);
		return LV2_STATE_SUCCESS;
	}

	static const void* get (void* ctx, uint32_t key, size_t* size, uint32_t* type, uint32_t* flags)
	{
		const auto& s = *static_cast<const Snapshot*> (ctx);
		CHECK (key == 9);
		*size = s.bytes;
		*type = s.kind;
		*flags = s.flags;
		return &s.value;
	}
};

struct Client {
	LV2_URID_Map map {nullptr, map_uri};
	LV2_Feature feature {LV2_URID__map, &map};
	const LV2_Feature* features[2] {&feature, nullptr};
	LilvInstance* instance;
	const LV2_State_Interface* state;
	float port[10] {0, 0, .125f, 3.5f, 22.5f, 1};

	explicit Client (const LilvPlugin* plugin)
	{
		instance = lilv_plugin_instantiate (plugin, 48000, features);
		CHECK (instance);
		state = static_cast<const LV2_State_Interface*> (lilv_instance_get_extension_data (instance, LV2_STATE__interface));
		CHECK (state);
		for (unsigned i = 2; i < 10; ++i) {
			lilv_instance_connect_port (instance, i, &port[i]);
		}
		lilv_instance_activate (instance);
		tick ();
		CHECK (port[7] == latency && port[8] == 1 && port[9] == 0);
	}

	~Client ()
	{
		lilv_instance_deactivate (instance);
		lilv_instance_free (instance);
	}

	Snapshot save ()
	{
		Snapshot s;
		CHECK (state->save (lilv_instance_get_handle (instance), Snapshot::store, &s, 0, features) == LV2_STATE_SUCCESS);
		return s;
	}

	LV2_State_Status restore (Snapshot& s)
	{
		return state->restore (lilv_instance_get_handle (instance), Snapshot::get, &s, 0, features);
	}

	void run (float* in, float* out, unsigned count)
	{
		lilv_instance_connect_port (instance, 0, in);
		lilv_instance_connect_port (instance, 1, out);
		lilv_instance_run (instance, count);
		CHECK (port[7] == latency);
	}

	void tick ()
	{
		float x = 0;
		run (&x, &x, 0);
	}

	void expect (float status)
	{
		const auto end = Clock::now () + 2s;
		do {
			tick ();
			if (port[8] == status) {
				return;
			}
			std::this_thread::sleep_for (1ms);
		} while (Clock::now () < end);
		CHECK (false);
	}
};

void
live (const LilvPlugin* plugin)
{
	Client c (plugin);
	const auto descriptor = lilv_instance_get_descriptor (c.instance);
	const auto other = std::filesystem::current_path ().string () + "/";
	CHECK (!descriptor->instantiate (descriptor, 48000, other.c_str (), c.features));
	CHECK (children ().size () == 1);
	c.port[2] = NAN; // Default threshold of 0.25
	c.port[3] = 2;
	c.port[4] = -1; // Clamp to 1 ms
	c.port[5] = 0;
	for (unsigned i = 0; i < 10; ++i) {
		Audio input, output;
		input.fill (.75f);
		input[1] = INFINITY;
		c.run (input.data (), output.data (), block);
		for (unsigned j = 0; j < block; ++j) {
			CHECK (output[j] == (i < 4 || j == 1 ? 0 : .5f));
		}
		std::this_thread::sleep_for (10ms);
	}
	CHECK (c.port[8] == 1 && c.port[9] == 0);
	std::puts ("PASS live, wrong bundle rejected, NaN threshold, clamped release and silent nonfinite input");
}

void
automation (const LilvPlugin* plugin)
{
	Client c (plugin);
	CHECK (children ().size () == 1);
	std::vector<float> expected (latency, 0);
	float peak = 0;
	unsigned position = 0;
	for (unsigned n = 0; n < 80; ++n) {
		const unsigned lengths[] = {1, 253, 1, 255, 256, 511, 4097};
		const unsigned count = lengths[n % 7];
		c.port[2] = .0625f + float (n % 4) * .03125f;
		c.port[3] = 1.f + float (n % 5) * 1.25f;
		c.port[4] = 2.5f + float (n % 9) * 3.5f;
		const float decay = 1.f - 1000.f / (48000.f * c.port[4]);
		std::vector<float> pcm (count);
		for (unsigned j = 0; j < count; ++j) {
			const auto i = position + j;
			const float x = pcm[j] = i % 307 == 0 ? -.875f : float (int (i % 173) - 86) / 512.f;
			peak = std::max (std::abs (x), peak * decay);
			const float gain = peak > c.port[2] && c.port[3] > 1 ?
			                   (c.port[2] + (peak - c.port[2]) / c.port[3]) / peak : 1;
			expected.push_back (gain * x);
		}
		c.run (pcm.data (), pcm.data (), count);
		CHECK (std::equal (pcm.begin (), pcm.end (), expected.begin () + position));
		position += count;
	}
	std::array<float, latency> zeros {}, tail;
	c.run (zeros.data (), tail.data (), latency);
	CHECK (std::equal (tail.begin (), tail.end (), expected.begin () + position));
	CHECK (c.port[9] == 0 && c.port[8] == 1);
	std::printf ("PASS controls, in-place + separate, %u samples exact, latency 1020\n", position);
}

std::vector<float>
continuation (Client& c)
{
	std::vector<float> next (6 * block + latency, .0625f);
	c.run (next.data (), next.data (), next.size ());
	CHECK (c.port[9] == 0 && c.port[8] == 1);
	return {next.begin () + latency, next.end ()};
}

void
checkpoint (LilvWorld* world, const LilvPlugin* plugin)
{
	std::string turtle;
	Snapshot saved;
	std::vector<float> expected;
	{
		Client original (plugin);
		Audio first {};
		first.back () = -.9375f;
		original.run (first.data (), first.data (), block);
		saved = original.save ();
		CHECK (saved.value == .9375f);
		LV2_URID_Unmap names {nullptr, unmap_uri};
		auto state = lilv_state_new_from_instance (plugin, original.instance, &original.map, nullptr,
		                                           nullptr, nullptr, nullptr, nullptr, nullptr, 0, original.features);
		CHECK (state);
		char* str = lilv_state_to_string (world, &original.map, &names, state, "urn:dawlab:checkpoint", nullptr);
		CHECK (str);
		turtle = str;
		lilv_free (str);
		lilv_state_free (state);
		CHECK (turtle.find ("peak-v1") != std::string::npos);
		expected = continuation (original);
	}
	CHECK (children ().empty ());
	Client restored (plugin);
	lilv_instance_deactivate (restored.instance);
	auto state = lilv_state_new_from_string (world, &restored.map, turtle.c_str ());
	CHECK (state);
	lilv_state_restore (state, restored.instance, nullptr, nullptr, 0, restored.features);
	lilv_state_free (state);
	lilv_instance_activate (restored.instance);
	CHECK (restored.save ().value == saved.value);
	for (int i = 0; i < 5; ++i) {
		auto bad = saved;
		if (i == 0) bad.value = NAN;
		if (i == 1) bad.value = 17.f;
		if (i == 2) bad.bytes = 8;
		if (i == 3) bad.kind = 42;
		if (i == 4) bad.flags = 0;
		CHECK (restored.restore (bad) == LV2_STATE_ERR_BAD_TYPE);
		CHECK (restored.save ().value == saved.value);
	}
	CHECK (continuation (restored) == expected);
	lilv_instance_deactivate (restored.instance);
	lilv_instance_activate (restored.instance);
	auto cold = continuation (restored);
	CHECK (cold != expected && cold.front () == .0625f && expected.front () < .0625f);
	std::puts ("PASS LV2 State Turtle nonzero peak 0.9375, 1530 continuation samples, invalid state and cold activation");
}

void
failure (const LilvPlugin* plugin, bool timeout)
{
	Client anchor (plugin);
	const auto survivor = children ();
	CHECK (survivor.size () == 1);
	Client victim (plugin);
	const auto initial = children ();
	CHECK (initial.size () == 2);
	victim.port[5] = 0;
	victim.port[3] = timeout ? 19 : 20;
	anchor.port[3] = 2.5f;
	const auto start = Clock::now ();
	Clock::duration longest {};
	for (unsigned i = 0; i < 24; ++i) {
		if (i == 12) {
			victim.expect (timeout ? 3 : 2);
			CHECK (children () == survivor);
			if (timeout) {
				CHECK (Clock::now () - start >= 190ms);
			}
			victim.port[3] = 2.5f;
			victim.port[6] = 1;
			victim.tick ();
			victim.port[6] = 0;
			victim.expect (1);
			auto now = children ();
			CHECK (now.size () == 2 && now.count (*survivor.begin ()) && now != initial);
			victim.port[5] = 1;
		}
		Audio a, b;
		a.fill (i % 2 ? -.75f : .75f);
		b.fill (-.75f);
		const auto before = Clock::now ();
		victim.run (a.data (), a.data (), block);
		if (i < 12) {
			longest = std::max (longest, Clock::now () - before);
		}
		anchor.run (b.data (), b.data (), block);
		for (unsigned j = 0; j < block; ++j) {
			const float value = i < 4 ? 0 : i < 16 ? .75f : .375f;
			CHECK (a[j] == (i % 2 ? -value : value));
			CHECK (b[j] == (i < 4 ? 0 : -.375f));
		}
	}
	CHECK (longest < 100ms && victim.port[9] == 12 && anchor.port[9] == 0);
	std::printf ("PASS %s, live max %.3f ms, 12 dry, survivor intact and restart\n",
	             timeout ? "timeout" : "crash", std::chrono::duration<double, std::milli> (longest).count ());
}
} // namespace

int main (int argc, char** argv)
{
	CHECK (argc == 3);
	terms[9] = std::string (uri) + "#peak-v1";
	terms[17] = LV2_ATOM__Float;
	auto world = lilv_world_new ();
	auto path = lilv_new_file_uri (world, nullptr, (std::string (argv[1]) + "/").c_str ());
	lilv_world_load_bundle (world, path);
	auto id = lilv_new_uri (world, uri);
	auto plugin = lilv_plugins_get_by_uri (lilv_world_get_all_plugins (world), id);
	CHECK (plugin && lilv_plugin_verify (plugin) && lilv_plugin_get_num_ports (plugin) == 10);
	CHECK (lilv_plugin_has_latency (plugin) && lilv_plugin_get_latency_port_index (plugin) == 7);
	if (!std::strcmp (argv[2], "signal")) {
		live (plugin);
		automation (plugin);
		checkpoint (world, plugin);
	} else {
		CHECK (!std::strcmp (argv[2], "fault"));
		failure (plugin, true);
		failure (plugin, false);
	}
	lilv_node_free (id);
	lilv_node_free (path);
	lilv_world_free (world);
	CHECK (children ().empty () && waitpid (-1, nullptr, WNOHANG) == -1 && errno == ECHILD);
}
