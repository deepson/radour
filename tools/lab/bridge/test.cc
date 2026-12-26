// SPDX-License-Identifier: GPL-3.0-or-later
// A black-box LV2 host. It intentionally shares no code with the bridge.
#include <lilv/lilv.h>
#include <lv2/core/lv2.h>

#include <algorithm>
#include <cerrno>
#include <chrono>
#include <csignal>
#include <cstdio>
#include <cstdlib>
#include <filesystem>
#include <fstream>
#include <limits>
#include <sys/wait.h>
#include <thread>
#include <unistd.h>
#include <vector>

namespace {

using namespace std::chrono_literals;
namespace fs = std::filesystem;
using Clock = std::chrono::steady_clock;
using Audio = std::vector<float>;

#define CHECK(test) do { if (!(test)) { std::fprintf (stderr, "%d: failed %s\n", __LINE__, #test); std::exit (1); } } while (0)

constexpr size_t latency = 1024;

struct Client {
	LilvInstance* instance;
	float gain = .5f;
	float offline = 0;
	float restart = 0;
	float delay = -1;
	float status = -1;
	float misses = -1;

	Client (const LilvPlugin* plugin)
		: instance (lilv_plugin_instantiate (plugin, 48000, nullptr))
	{
		CHECK (instance);
		lilv_instance_connect_port (instance, 2, &gain);
		lilv_instance_connect_port (instance, 3, &offline);
		lilv_instance_connect_port (instance, 4, &restart);
		lilv_instance_connect_port (instance, 5, &delay);
		lilv_instance_connect_port (instance, 6, &status);
		lilv_instance_connect_port (instance, 7, &misses);
		lilv_instance_activate (instance);
		tick ();
	}

	~Client ()
	{
		lilv_instance_deactivate (instance);
		lilv_instance_free (instance);
	}

	void run (float* in, float* out, size_t count)
	{
		lilv_instance_connect_port (instance, 0, in);
		lilv_instance_connect_port (instance, 1, out);
		lilv_instance_run (instance, count);
		CHECK (delay == latency);
	}

	void tick ()
	{
		float zero = 0;
		run (&zero, &zero, 0);
	}

	void expect (float wanted)
	{
		const auto deadline = Clock::now () + 2s;
		do {
			tick ();
			if (status == wanted) {
				return;
			}
			std::this_thread::sleep_for (1ms);
		} while (Clock::now () < deadline);
		std::fprintf (stderr, "last status %g, expected %g\n", status, wanted);
		CHECK (false);
	}

	void recover ()
	{
		restart = 1;
		tick ();
		restart = 0;
		expect (1);
	}

	void clear ()
	{
		lilv_instance_deactivate (instance);
		lilv_instance_activate (instance);
		tick ();
		CHECK (misses == 0);
	}
};

// The only child of this test program must be our own worker. Never use a
// system-wide process lookup, a PID supplied by a plugin or a process group.
pid_t
worker ()
{
	pid_t child = -1;
	for (const auto& entry : fs::directory_iterator ("/proc/self/task")) {
		std::ifstream children (entry.path () / "children");
		pid_t pid;
		while (children >> pid) {
			CHECK (child == -1 && pid > 1 && pid != getpid ());
			child = pid;
		}
	}
	std::string name;
	std::ifstream ("/proc/" + std::to_string (child) + "/comm") >> name;
	CHECK (name == "bridge-host");
	return child;
}

void
no_children ()
{
	CHECK (waitpid (-1, nullptr, WNOHANG) == -1 && errno == ECHILD);
}

float
signal_at (size_t i)
{
	return float (1 + (i * 127 + i / 256) % 509) / (i & 1 ? 512.f : -512.f);
}

void
offline_pcm (Client& c)
{
	constexpr size_t length = 96037;
	const size_t sizes[] = {1, 7, 63, 255, 256, 511, 1024, 4097, 17};
	const float gains[] = {1.5f, .25f, 0.f, 2.f, .75f};
	c.offline = 1;
	Audio pcm (length + latency, 0.f);
	Audio reference (length, 0.f);
	for (size_t i = 0; i < length; ++i) {
		pcm[i] = signal_at (i);
	}
	for (size_t pos = 0, j = 0; pos < length; ++j) {
		const size_t n = std::min (sizes[j % std::size (sizes)], length - pos);
		c.gain = gains[j % std::size (gains)];
		for (size_t k = pos; k < pos + n; ++k) {
			reference[k] = pcm[k] * c.gain;
		}
		c.run (&pcm[pos], &pcm[pos], n);
		pos += n;
	}
	// Flush the last partial packet, then compensate exactly the reported delay.
	c.run (&pcm[length], &pcm[length], c.delay);
	CHECK (std::all_of (pcm.begin (), pcm.begin () + latency, [] (float x) { return x == 0; }));
	CHECK (std::equal (reference.begin (), reference.end (), pcm.begin () + size_t (c.delay)));
	CHECK (c.misses == 0 && c.status == 1);
	std::printf ("offline: %zu exact frames, 48 kHz, latency %.0f, misses %.0f\n", length, c.delay, c.misses);
}

void
live_pcm (Client& c)
{
	c.clear ();
	c.offline = 0;
	c.gain = .5f;
	Audio in (latency * 2), out (latency * 2);
	in[0] = 1.f;
	in[latency - 1] = -.25f;
	c.run (in.data (), out.data (), latency);
	std::this_thread::sleep_for (30ms);
	c.run (&in[latency], &out[latency], latency);
	for (size_t i = 0; i < out.size (); ++i) {
		CHECK (out[i] == (i < latency ? 0.f : in[i - latency] * c.gain));
	}
	CHECK (c.misses == 0);
	std::puts ("live: exact delayed impulses, separate buffers");
}

// Start from an empty delay line and keep the last four packets across
// restart. A failed block must appear dry exactly once at its own position.
void
failure (Client& c, bool hang)
{
	c.clear ();
	c.offline = 0;
	c.gain = .25f;
	const pid_t pid = worker ();
	CHECK (kill (pid, SIGSTOP) == 0);
	int status;
	CHECK (waitpid (pid, &status, WUNTRACED) == pid && WIFSTOPPED (status));
	const size_t before = hang ? latency * 8 : 512;
	Audio in (before + 2 * latency);
	Audio out (in.size ());
	for (size_t i = 0; i < in.size (); ++i) {
		in[i] = signal_at (i);
	}
	const auto begin = Clock::now ();
	c.run (in.data (), out.data (), before);
	const auto elapsed = Clock::now () - begin;
	CHECK (elapsed < 150ms && c.status == 1);
	if (!hang) {
		CHECK (kill (pid, SIGKILL) == 0);
	}
	c.expect (hang ? 3 : 2);
	no_children ();
	c.recover ();
	CHECK (worker () != pid);
	c.offline = 1;
	c.run (&in[before], &out[before], 2 * latency);
	for (size_t i = 0; i < out.size (); ++i) {
		const float expected = i < latency ? 0.f : in[i - latency] * (i < latency + before ? 1.f : c.gain);
		CHECK (out[i] == expected);
	}
	CHECK (c.misses == before / 256);
	std::printf ("%s: child %d, live callback %.3f ms, %.0f dry blocks, recovered as %d\n",
	             hang ? "timeout" : "crash", pid, std::chrono::duration<double, std::milli> (elapsed).count (),
	             c.misses, worker ());
}

// Miss exactly the first sample of a packet, resume the same worker,
// then consume the rest. The fallback decision must not change mid-packet.
void
late_reply (Client& c)
{
	c.clear ();
	c.offline = 0;
	c.gain = .125f;
	const auto pid = worker ();
	CHECK (kill (pid, SIGSTOP) == 0);
	int status;
	CHECK (waitpid (pid, &status, WUNTRACED) == pid && WIFSTOPPED (status));
	Audio pcm (latency * 2);
	std::fill_n (pcm.begin (), latency, .5f);
	c.run (pcm.data (), pcm.data (), latency + 1);
	CHECK (c.misses == 1);
	CHECK (kill (pid, SIGCONT) == 0);
	std::this_thread::sleep_for (30ms);
	c.offline = 1;
	auto tail = &pcm[latency + 1];
	c.run (tail, tail, latency - 1);
	for (size_t i = 0; i < latency; ++i) {
		CHECK (pcm[i + latency] == (i < 256 ? .5f : .0625f));
	}
	CHECK (c.misses == 1 && c.status == 1 && worker () == pid);
	std::puts ("late reply discarded across a split callback");
}

void
plugin_abort (const LilvPlugin* plugin, const fs::path& path)
{
	fs::rename (path / "gain.so", path / "good.so");
	fs::rename (path.parent_path () / "fault.so", path / "gain.so");
	Client c (plugin);
	CHECK (c.status == 1);
	c.offline = 1;
	Audio pcm (latency * 2, .75f);
	c.run (pcm.data (), pcm.data (), pcm.size ());
	c.expect (2);
	CHECK (c.misses == 4);
	for (size_t i = 0; i < pcm.size (); ++i) {
		CHECK (pcm[i] == (i < latency ? 0.f : .75f));
	}
	no_children ();
	fs::rename (path / "good.so", path / "gain.so");
	c.recover ();
	c.clear ();
	offline_pcm (c);
	std::puts ("abort inside LADSPA run, dry fallback, replacement and re-render OK");
}

void
bad_result (Client& c)
{
	c.clear ();
	c.gain = 4;
	c.offline = 1;
	Audio pcm (latency + 256);
	pcm[0] = std::numeric_limits<float>::max (); // force overflow inside LADSPA
	pcm[1] = std::numeric_limits<float>::quiet_NaN ();
	c.run (pcm.data (), pcm.data (), pcm.size ());
	c.expect (4);
	CHECK (pcm[latency] == std::numeric_limits<float>::max () && pcm[latency + 1] == 0);
	CHECK (c.misses == 1);
	c.recover ();
	std::puts ("non-finite output rejected, invalid input silenced");
}

} // namespace

int
main (int argc, char** argv)
{
	CHECK (argc == 2);
	const fs::path path (argv[1]);
	LilvWorld* world = lilv_world_new ();
	auto bundle = lilv_new_file_uri (world, nullptr, (path.string () + "/").c_str ());
	lilv_world_load_bundle (world, bundle);
	auto uri = lilv_new_uri (world, "urn:dawlab:bridge-gain");
	const auto plugin = lilv_plugins_get_by_uri (lilv_world_get_all_plugins (world), uri);
	CHECK (plugin && lilv_plugin_verify (plugin));
	CHECK (lilv_plugin_has_latency (plugin) && lilv_plugin_get_latency_port_index (plugin) == 5);
	auto fw = lilv_new_uri (world, LV2_CORE__freeWheeling);
	auto input = lilv_new_uri (world, LV2_CORE__InputPort);
	const auto port = lilv_plugin_get_port_by_designation (plugin, input, fw);
	CHECK (port && lilv_port_get_index (plugin, port) == 3);

	{
		Client c (plugin);
		CHECK (c.status == 1);
		std::printf ("LV2 client %d, LADSPA host %d\n", getpid (), worker ());
		offline_pcm (c);
		live_pcm (c);
		failure (c, true);
		failure (c, false);
		late_reply (c);
		bad_result (c);
	}
	no_children ();
	plugin_abort (plugin, path);
	no_children ();
	fs::rename (path / "bridge-host", path / "hidden");
	Clock::time_point closing;
	{
		Client c (plugin);
		CHECK (c.status == 5);
		fs::rename (path / "hidden", path / "bridge-host");
		c.recover ();
		CHECK (kill (worker (), SIGSTOP) == 0);
		Audio in (256, .25f);
		c.run (in.data (), in.data (), in.size ());
		closing = Clock::now ();
	} // Close with the child stopped and a transaction pending.
	CHECK (Clock::now () - closing < 1500ms);
	no_children ();
	lilv_node_free (input);
	lilv_node_free (fw);
	lilv_node_free (uri);
	lilv_node_free (bundle);
	lilv_world_free (world);
	std::puts ("missing executable, restart and cleanup with stopped child: OK");
}
