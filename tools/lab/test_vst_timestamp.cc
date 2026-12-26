// SPDX-License-Identifier: GPL-3.0-or-later
// Exercise the linked cache lookup logic, never discover or dlopen a module.
#include <chrono>
#include <cstdlib>
#include <fcntl.h>
#include <filesystem>
#include <fstream>
#include <functional>
#include <iostream>
#include <stdexcept>
#include <string>
#include <sys/stat.h>
#include <thread>
#include <unistd.h>

#include "ardour/vst2_scan.h"
#include "ardour/vst3_scan.h"
#include "lab_vst_cache.h"

namespace {
using std::string;
constexpr time_t second = 1700000000;
constexpr long nanos = 678123000;

void require (bool ok, string const& msg)
{
	if (!ok) throw std::runtime_error (msg);
}

struct stat metadata (string const& file)
{
	struct stat st;
	require (::stat (file.c_str (), &st) == 0, "stat " + file);
	return st;
}

void timestamp (string const& file, time_t sec, long ns = 0)
{
	timespec times[] = {{0, UTIME_OMIT}, {sec, ns}};
	require (utimensat (AT_FDCWD, file.c_str (), times, 0) == 0, "utimensat " + file);
	auto m = metadata (file).st_mtim;
	require (m.tv_sec == sec && m.tv_nsec == ns, "timestamp precision " + file);
}

void write_file (string const& file, string const& data)
{
	std::ofstream out (file, std::ios::binary | std::ios::trunc);
	out << data;
	out.close ();
	require (out.good (), "write " + file);
}

// ctime belongs to the kernel. Wait for a *verified* change, not a fixed delay.
template<class Mutate>
void change (string const& file, Mutate mutate)
{
	auto before = metadata (file);
	auto until = std::chrono::steady_clock::now () + std::chrono::seconds (2);
	do {
		mutate ();
		auto after = metadata (file);
		require (before.st_ino == after.st_ino && before.st_size == after.st_size &&
		         before.st_mtim.tv_sec == after.st_mtim.tv_sec &&
		         before.st_mtim.tv_nsec == after.st_mtim.tv_nsec, "mutation did not preserve inode, size and mtime");
		if (before.st_ctim.tv_sec != after.st_ctim.tv_sec ||
		    before.st_ctim.tv_nsec != after.st_ctim.tv_nsec) return;
		std::this_thread::sleep_for (std::chrono::milliseconds (2));
	} while (std::chrono::steady_clock::now () < until);
	throw std::runtime_error ("cannot advance ctime");
}

int exercise (bool v3)
{
	string const type = v3 ? "VST3" : "VST2";
	string const file = string (getenv ("HOME")) + "/" + type + " заглушка.so";
	auto cache_name = v3 ? ARDOUR::vst3_cache_file : ARDOUR::vst2_cache_file;
	auto lookup = v3 ? ARDOUR::vst3_valid_cache_file : ARDOUR::vst2_valid_cache_file;
	string const cache = cache_name (file);
	require (cache.find (string (getenv ("XDG_CACHE_HOME")) + "/") == 0, "cache escaped temporary profile");
	int total = 0, failures = 0;
	auto expect = [&] (string const& label, bool valid, bool fresh = false) {
		++total;
		bool is_new = !fresh;
		auto found = lookup (file, false, &is_new);
		if (is_new != fresh || found != (valid ? cache : "")) {
			++failures;
			std::cerr << "FAIL " << type << ' ' << label << " expected valid=" << valid
			          << " is_new=" << fresh << " got valid=" << !found.empty () << " is_new=" << is_new << '\n';
		}
	};
	auto scan = [&] (bool stamp = true, int version = 0) {
		XMLTree tree;
		auto* root = tree.set_root (new XMLNode (type + "Cache"));
		if (stamp) DAWLab::stamp_vst (*root, file);
		require ((root->property ("dawlab-module-stat") != nullptr) == stamp, "scan timestamp missing");
		root->set_property ("version", version ? version : (v3 ? 3 : 1));
		root->set_property (v3 ? "module" : "binary", file);
		if (v3) root->set_property ("bundle", file + ".vst3");
		else root->set_property ("arch", ARDOUR::vst2_arch ());
		require (tree.write (cache), "write " + cache);
		timestamp (cache, second);
	};
	auto stale = [&] (string const& label) {
		timestamp (cache, second);
		expect (label + " (tie)", false);
		timestamp (cache, second + 1);
		expect (label + " (newer cache)", false);
	};

	write_file (file, "AAAA");
	timestamp (file, second, nanos);
	expect ("uncached module", false, true);
	scan (false);
	expect ("legacy tie", false);
	timestamp (cache, second - 1);
	expect ("legacy older", false);
	timestamp (cache, second + 1);
	expect ("legacy newer", true);
	XMLTree malformed;
	require (malformed.read (cache) && malformed.root (), "legacy XML");
	malformed.root ()->set_property ("dawlab-module-stat", "");
	require (malformed.write (cache), "empty stamp");
	stale ("empty stamp is not legacy");
	scan ();
	expect ("same second, rounded cache", true);
	timestamp (cache, second, nanos);
	expect ("same nanosecond", true);
	timestamp (cache, second - 1);
	expect ("older despite stamp", false);
	timestamp (cache, second + 1);
	expect ("newer with matching stamp", true);

	write_file (file + ".new", "BBBB");
	timestamp (file + ".new", second, nanos);
	auto old = metadata (file);
	require (rename ((file + ".new").c_str (), file.c_str ()) == 0, "atomic replacement");
	require (metadata (file).st_ino != old.st_ino && metadata (file).st_size == old.st_size, "replacement identity");
	stale ("same-size replacement with restored mtime");
	scan ();
	expect ("rescan replacement", true);
	change (file, [&] { write_file (file, "CCCC"); timestamp (file, second, nanos); });
	stale ("in-place edit with restored mtime");
	scan ();
	change (file, [&] {
		auto mode = metadata (file).st_mode & S_IWUSR ? 0400 : 0600;
		require (chmod (file.c_str (), mode) == 0, "chmod");
	});
	stale ("ctime change only");
	scan ();
	timestamp (file, second, nanos + 1000);
	stale ("subsecond mtime change");
	timestamp (file, second + 2);
	expect ("module newer than cache", false);
	timestamp (file, second, nanos);
	if (v3) {
		scan (true, 2);
		stale ("obsolete VST3 schema");
	}
	scan ();
	auto length = metadata (cache).st_size;
	require (truncate (cache.c_str (), length / 2) == 0, "truncate XML");
	stale ("truncated XML");
	scan ();
	require (unlink (file.c_str ()) == 0, "remove synthetic module");
	expect ("missing module", false);
	std::cout << type << ": " << total - failures << "/" << total << " cache checks passed\n";
	return failures;
}

// Model the directory layout, not the bridge. Every file is inert test data.
int probe_boundary (bool v3, bool native = false, bool x86 = false)
{
	namespace fs = std::filesystem;
	string const type = v3 ? (x86 ? "VST3-32" : "VST3-64") : "VST2";
	string const label = type + (native ? " native" : " yabridge");
	fs::path const home = fs::path (getenv ("HOME")) / label;
	auto const dir = home / (v3 ? ".vst3" : ".vst") / (native ? "yabridge-other" : "yabridge") / "Vendor";
	auto const bundle = dir / "Probe.vst3";
	auto const module = v3 ? bundle / (x86 ? "Contents/i386-linux" : "Contents/x86_64-linux") / "Probe.so"
	                       : dir / "Probe.so";
	auto const link = v3 ? bundle / (x86 ? "Contents/x86-win" : "Contents/x86_64-win") / "Probe.vst3"
	                     : dir / "Probe.dll";
	auto const target = home / (v3 ? "Windows.vst3" : "Windows.dll");
	fs::create_directories (module.parent_path ());
	fs::create_directories (link.parent_path ());
	write_file (module, "WRAP");
	write_file (target, "WIN1");
	timestamp (module, second, nanos);
	timestamp (target, second, nanos);
#if defined(__x86_64__)
	if (v3 && !x86) require (ARDOUR::module_path_vst3 (bundle) == module.string (), "VST3 module lookup");
#endif

	auto cache_name = v3 ? ARDOUR::vst3_cache_file : ARDOUR::vst2_cache_file;
	auto lookup = v3 ? ARDOUR::vst3_valid_cache_file : ARDOUR::vst2_valid_cache_file;
	string const cache = cache_name (module);
	int total = 0, failures = 0;
	auto publish = [&] (bool old = false) {
		XMLTree tree;
		auto* root = tree.set_root (new XMLNode (v3 ? "VST3Cache" : "VST2Cache"));
		DAWLab::stamp_vst (*root, module);
		require ((root->property ("dawlab-windows-stat") == nullptr) == native, "wrapper scope " + label);
		if (old) root->remove_property ("dawlab-windows-stat");
		root->set_property ("version", v3 ? 3 : 1);
		root->set_property (v3 ? "module" : "binary", module.string ());
		root->set_property (v3 ? "bundle" : "arch", v3 ? bundle.string () : ARDOUR::vst2_arch ());
		fs::remove (cache);
		require (tree.write (cache), "wrapper XML");
		timestamp (cache, second);
		fs::permissions (cache, fs::perms::owner_read);
	};
	auto expect = [&] (char const* step, bool valid) {
		++total;
		auto before = metadata (cache);
		XMLTree tree;
		require (tree.read (cache) && tree.root (), "reading " + cache);
		require (DAWLab::valid_vst_stamp (metadata (module), before, *tree.root (), module) == valid,
		         label + " header check: " + step);
		bool is_new = true;
		auto path = lookup (module, false, &is_new);
		auto after = metadata (cache);
		require (DAWLab::vst_stamp (before) == DAWLab::vst_stamp (after), "lookup modified cache");
		if (is_new || path != (valid ? cache : "")) {
			std::cerr << "FAIL " << label << " " << step << " expected valid=" << valid << '\n';
			++failures;
		}
	};

	publish (true);
	expect ("pre-upgrade standalone module", true);
	publish ();
	expect ("no adjacent link", true);
	write_file (link, "FILE");
	expect ("ordinary file is not a bridge link", true);
	fs::remove (link);
	fs::create_symlink (target, link);
	expect ("link appeared", native);
	publish (true);
	timestamp (cache, second + 1);
	expect ("pre-upgrade cache with link", native);
	publish ();
	expect ("read-only cache with link", true);
	change (target, [&] { write_file (target, "WIN2"); timestamp (target, second, nanos); });
	expect ("target changed in place", native);
	timestamp (cache, second + 1);
	expect ("target changed under newer cache", native);
	publish ();
	fs::create_symlink (target, home / "new-link");
	fs::rename (home / "new-link", link);
	expect ("replaced link to same target", native);
	publish ();
	write_file (home / "replacement", "WIN3");
	timestamp (home / "replacement", second, nanos);
	fs::rename (home / "replacement", target);
	expect ("replaced target, same size and mtime", native);
	publish ();
	fs::remove (target);
	expect ("dangling link", native);
	publish ();
	expect ("still dangling after scan", native);
	write_file (target, "WIN4");
	timestamp (target, second, nanos);
	publish ();
	expect ("target restored and rescanned", true);
	fs::remove (link);
	expect ("link disappeared", native);
	publish ();
	expect ("re-indexed standalone module", true);

	if (v3 && !x86) {
		// yabridge can load 32-bit Windows VST3s on a 64-bit Linux host.
		auto const win32 = bundle / "Contents/x86-win/Probe.vst3";
		auto const other_target = home / "Windows32.vst3";
		fs::create_directories (win32.parent_path ());
		write_file (other_target, "ALT1");
		timestamp (other_target, second, nanos);
		fs::create_symlink (other_target, win32);
		expect ("32-bit Windows link appeared", native);
		publish ();
		expect ("32-bit Windows plugin on a 64-bit host", true);
		fs::create_symlink (target, link);
		expect ("64-bit Windows link added to 32-bit", native);
		publish ();
		expect ("both Windows variants", true);
		change (other_target, [&] { write_file (other_target, "ALT2"); timestamp (other_target, second, nanos); });
		expect ("32-bit target changed alongside 64-bit", native);
		publish ();
		change (target, [&] { write_file (target, "WIN5"); timestamp (target, second, nanos); });
		expect ("64-bit target changed alongside 32-bit", native);
		publish ();
		fs::remove (win32);
		expect ("32-bit link removed alongside 64-bit", native);
	}

	bool is_new = false;
	auto const other = home / "rev-2" / module.lexically_relative (home);
	fs::create_directories (other.parent_path ());
	fs::create_hard_link (module, other);
	require (cache_name (other) != cache && lookup (other, false, &is_new).empty () && is_new,
	         "new path must have an independent cache key");
	std::cout << label << ": " << total - failures << "/" << total << " peer checks passed\n";
	return failures;
}
} // namespace

int main ()
{
	try {
		require (getenv ("HOME") && getenv ("XDG_CACHE_HOME") &&
		         string (getenv ("HOME")) + "/cache" == getenv ("XDG_CACHE_HOME"), "use test_vst_timestamp.py");
		int errors = exercise (false);
		errors += exercise (true);
		for (bool native : {false, true}) {
			errors += probe_boundary (false, native);
			errors += probe_boundary (true, native);
		}
		errors += probe_boundary (true, false, true);
		return errors ? 1 : 0;
	} catch (std::exception const& e) {
		std::cerr << e.what () << '\n';
		return 2;
	}
}
