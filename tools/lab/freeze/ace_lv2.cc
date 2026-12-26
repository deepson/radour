// SPDX-License-Identifier: GPL-3.0-or-later
// Private one-shot mono host for the pinned DAW-Lab-Linux-61 ACE binary.
#include <algorithm>
#include <array>
#include <cerrno>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <dlfcn.h>
#include <limits.h>
#include <openssl/sha.h>
#include <seccomp.h>
#include <sys/stat.h>
#include <vector>

#include <lv2/core/lv2.h>
#include <lv2/state/state.h>

#include "isolate.h"

namespace {
constexpr unsigned block = 128;
constexpr unsigned rate = 48000;
constexpr char digest[] = "cb452e5d3bbbe22de1088dc2467fab1fa1c97335fedc415298709c28c0e895a6";

void check (bool ok, const char* message)
{
	if (!ok) {
		throw std::runtime_error (message);
	}
}

void restrict_host ()
{
	isolate ("home", "a-comp.lv2");
	// The executable itself is in the parent directory and should be inaccessible.
	check (open ("ace-worker", O_RDONLY | O_CLOEXEC) == -1 && errno == EACCES, "Landlock check failed");
	auto ctx = seccomp_init (SCMP_ACT_ALLOW);
	check (ctx, "seccomp unavailable");
	for (int call : {SCMP_SYS (socket), SCMP_SYS (socketpair), SCMP_SYS (connect),
	                 SCMP_SYS (execve), SCMP_SYS (execveat), SCMP_SYS (clone),
	                 SCMP_SYS (clone3), SCMP_SYS (fork), SCMP_SYS (vfork)}) {
		check (seccomp_rule_add (ctx, SCMP_ACT_ERRNO (EPERM), call, 0) == 0, "seccomp rule failed");
	}
	check (seccomp_load (ctx) == 0, "seccomp load failed");
	seccomp_release (ctx);
}

const LV2_Descriptor* load_ace ()
{
	// Hash the very descriptor handed to dlopen. No LV2 search or discovery.
	int fd = open ("a-comp.lv2/a-comp.so", O_RDONLY | O_NOFOLLOW | O_CLOEXEC | O_NONBLOCK);
	struct stat st {};
	std::array<unsigned char, 30048> binary;
	check (fd >= 0 && !fstat (fd, &st) && S_ISREG (st.st_mode) && st.st_nlink == 1 &&
	       st.st_size == static_cast<off_t> (binary.size ()), "Unexpected ACE file");
	check (read (fd, binary.data (), binary.size ()) == st.st_size, "Short ACE file");
	unsigned char hash[SHA256_DIGEST_LENGTH];
	check (SHA256 (binary.data (), binary.size (), hash), "SHA-256 unavailable");
	char hex[2 * SHA256_DIGEST_LENGTH + 1];
	for (unsigned i = 0; i < sizeof (hash); ++i) {
		std::snprintf (hex + 2 * i, 3, "%02x", hash[i]);
	}
	check (!std::strcmp (hex, digest), "ACE fingerprint mismatch");
	const auto path = std::string ("/proc/self/fd/") + std::to_string (fd);
	void* library = dlopen (path.c_str (), RTLD_NOW | RTLD_LOCAL);
	close (fd);
	if (!library) {
		throw std::runtime_error (dlerror ());
	}
	auto entry = reinterpret_cast<LV2_Descriptor_Function> (dlsym (library, "lv2_descriptor"));
	check (entry, "Missing LV2 descriptor");
	auto d = entry (0);
	check (d && !std::strcmp (d->URI, "urn:ardour:a-comp"), "Not ACE Compressor mono");
	check (d->extension_data && !d->extension_data (LV2_STATE__interface), "Unexpected LV2 State support");
	return d;
}

void process ()
{
	static_assert (sizeof (float) == 4, "Expected Float32");
	char cwd[PATH_MAX];
	check (getcwd (cwd, sizeof (cwd)), "Cannot identify isolated work directory");
	std::string bundle = std::string (cwd) + "/a-comp.lv2/";
	restrict_host ();
	uint32_t frames = 0, whole = 0;
	float ports[11] = {};
	check (std::fread (&frames, sizeof (frames), 1, stdin) == 1 && frames && frames <= 1000000 &&
	       std::fread (&whole, sizeof (whole), 1, stdin) == 1 && whole <= 1 &&
	       std::fread (ports, sizeof (float), 6, stdin) == 6, "Invalid request");
	check (ports[0] == 3 && ports[1] == 280 && ports[2] == 1 && ports[3] == 4 &&
	       ports[4] >= -60 && ports[4] <= 0 && ports[5] == 0, "Unsupported ACE settings");
	ports[9] = 0; // No sidechain.
	ports[10] = 1;
	std::vector<float> input (frames), output (frames);
	check (std::fread (input.data (), sizeof (float), frames, stdin) == frames &&
	       std::fgetc (stdin) == EOF && !std::ferror (stdin), "Incomplete or excessive PCM");
	for (float x : input) {
		check (std::isfinite (x), "Invalid input");
	}
	auto d = load_ace ();
	const LV2_Feature* features[] = {nullptr};
	auto instance = d->instantiate (d, rate, bundle.c_str (), features);
	check (instance, "ACE instantiation failed");
	for (unsigned p = 0; p < 11; ++p) {
		d->connect_port (instance, p, &ports[p]);
	}
	const unsigned quantum = whole ? frames : block;
	std::vector<float> silence (quantum, 0.f);
	d->connect_port (instance, 11, input.data ());
	d->connect_port (instance, 12, silence.data ());
	d->connect_port (instance, 13, output.data ());
	d->activate (instance);
	uint32_t calls = 0;
	for (unsigned start = 0; start < frames; start += quantum) {
		d->connect_port (instance, 11, input.data () + start);
		d->connect_port (instance, 13, output.data () + start);
		d->run (instance, std::min (quantum, frames - start));
		++calls;
	}
	d->deactivate (instance);
	d->cleanup (instance);
	for (float x : output) {
		check (std::isfinite (x), "Invalid ACE output");
	}
	check (std::fwrite (&calls, sizeof (calls), 1, stdout) == 1 &&
	       std::fwrite (output.data (), sizeof (float), frames, stdout) == frames &&
	       !std::fflush (stdout), "Cannot return PCM");
}
} // namespace

int main ()
{
	try {
		process ();
		return 0;
	} catch (std::exception const& error) {
		std::fprintf (stderr, "%s\n", error.what ());
		return 1;
	}
}
