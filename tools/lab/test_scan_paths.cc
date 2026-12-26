// SPDX-License-Identifier: GPL-3.0-or-later
// No GTK or ARDOUR::Config in this test. Only disposable scan metadata.
#define DAWLAB_TEST_SCAN_PATHS
#include "lab_scan_paths.cc"

#include <functional>
#include <iostream>

namespace {
using namespace DAWLab;

struct Model {
	std::string two, three;
	int writes = 0;
	bool reject_three = false;
	std::function<void ()> listener;

	Model (std::string a = {}, std::string b = {}) : two (std::move (a)), three (std::move (b)) {}
	std::string get_plugin_path_lxvst () const { return two; }
	std::string get_plugin_path_vst3 () const { return three; }
	bool set_plugin_path_lxvst (std::string const& val)
	{
		++writes;
		two = val;
		if (listener) listener ();
		return true;
	}
	bool set_plugin_path_vst3 (std::string const& val)
	{
		++writes;
		if (reject_three) return false;
		three = val;
		return true;
	}
};

void
put (fs::path const& path, std::string const& content)
{
	fs::create_directories (path.parent_path ());
	std::ofstream out (path, std::ios::binary);
	out << content;
	out.close ();
	g_assert_true (out.good ());
}

const auto accept = [] (Change const&, Change const&) { return true; };

template<typename F>
void
fails (F test)
{
	bool refused = false;
	try {
		test ();
	} catch (std::runtime_error const&) {
		refused = true;
	} catch (Json::exception const&) {
		refused = true;
	}
	g_assert_true (refused);
}

struct Fixture {
	ScanPaths paths;
	fs::path base, profile;
	Json marker, manifest;

	Fixture (fs::path const& data, bool two = true, bool three = true, bool proton = false)
	{
		paths.root = (data / "Studio").string ();
		paths.wine = (data / (proton ? "proton" : "Wine 9/wine")).string ();
		paths.prefix = (data / "Префикс & синтезаторы/pfx").string ();
		put (paths.wine, "inert loader fixture");
		const auto key = sha256 (paths.root + '\0' + paths.prefix + '\0' + paths.wine);
		base = data / "dawlab9/windows/scan" / key;
		profile = base / ("rev-" + std::string (32, 'b'));
		fs::create_directories (profile);
		g_assert_cmpint (chmod (base.c_str (), 0700), ==, 0);
		Json scan = Json::object ();
		if (two) {
			paths.vst2 = profile.string () + vst2_suffix;
			fs::create_directories (paths.vst2);
			scan["vst2"] = paths.vst2;
		}
		if (three) {
			paths.vst3 = profile.string () + vst3_suffix;
			fs::create_directories (paths.vst3);
			scan["vst3"] = paths.vst3;
		}
		manifest = {{"root", paths.root}, {"profile", profile.string ()}, {"scan", scan},
		            {"plugins", scan.size ()}, {"environment", {{"WINEPREFIX", paths.prefix},
		                                                       {"WINELOADER", proton ? "/mock/wine64" : paths.wine}}}};
		if (proton) manifest["proton"] = {{"script", paths.wine}};
		marker = {{"schema", 1}, {"profile", profile.string ()}, {"plugins", scan.size ()}, {"scan", scan}};
		publish ();
	}

	void publish ()
	{
		const auto raw = manifest.dump () + "\n";
		marker["sha256"] = sha256 (raw);
		put (profile / "profile.json", raw);
		put (base / "current.json", marker.dump ());
	}
};

void
migration (Fixture const& f, fs::path const& data)
{
	const auto& p = f.paths;
	const auto old = f.base.string () + "/rev-" + std::string (32, 'a');
	const auto other = f.base.parent_path ().string () + "/" + std::string (64, 'c') + "/rev-" + std::string (32, 'd');
	const auto lookalike = f.base.string () + "/rev-unknown" + vst2_suffix;
	const auto keep = "/a:/a::~/custom:$OTHER/path:" + other + vst2_suffix + ":" + lookalike;
	const auto previous = old + vst2_suffix;
	Model model (keep + ":" + previous + ":/end:" + previous + "/", "/VST3:" + old + vst3_suffix);
	const auto original = model;
	auto cancelled = register_paths (model, p, [&] (Change const& a, Change const& b) {
		const auto text = summary (p, a, b);
		for (auto const& path : {previous, p.vst2, p.vst3, p.wine, p.prefix}) {
			g_assert_true (text.find (path) != std::string::npos);
		}
		g_assert_true (text.find (lookalike) == std::string::npos);
		return false;
	});
	g_assert_true (cancelled == Outcome::Cancelled && !model.writes);
	g_assert_true (model.two == original.two && model.three == original.three);
	g_assert_true (register_paths (model, p, accept) == Outcome::Applied);
	g_assert_true (model.two == keep + ":" + p.vst2 + ":/end");
	g_assert_true (model.three == "/VST3:" + p.vst3);
	g_assert_cmpint (model.writes, ==, 2);
	auto same = register_paths (model, p, [] (Change const&, Change const&) {
		g_assert_not_reached ();
		return false;
	});
	g_assert_true (same == Outcome::Unchanged && model.writes == 2);

	Model empty;
	g_assert_true (register_paths (empty, p, accept) == Outcome::Applied);
	g_assert_true (empty.two == p.vst2 && empty.three == p.vst3);
	const auto alias = "$XDG_DATA_HOME" + p.vst2.substr (data.string ().size ());
	Model duplicates (alias + ":" + p.vst2 + "/./:/z", p.vst3 + "/");
	g_assert_true (register_paths (duplicates, p, accept) == Outcome::Applied);
	g_assert_true (duplicates.two == alias + ":/z" && duplicates.three == p.vst3 + "/");
	g_assert_cmpint (duplicates.writes, ==, 1);
	Model unresolved ("@default@", "/VST3");
	fails ([&] { register_paths (unresolved, p, accept); });
	g_assert_cmpint (unresolved.writes, ==, 0);
}

void
conflicts (Fixture& fixture)
{
	const auto& paths = fixture.paths;
	Model model ("/linux", "/existing");
	fails ([&] {
		register_paths (model, paths, [&] (Change const&, Change const&) {
			model.three = "/user-change";
			return true;
		});
	});
	g_assert_true (!model.writes && model.two == "/linux" && model.three == "/user-change");
	fails ([&] {
		register_paths (model, paths, [&] (Change const&, Change const&) {
			fixture.manifest["report"] = "changed";
			fixture.publish ();
			return true;
		});
	});
	g_assert_cmpint (model.writes, ==, 0);
	model.reject_three = true;
	fails ([&] { register_paths (model, paths, accept); });
	g_assert_true (model.two == "/linux" && model.three == "/user-change");
	model.reject_three = false;
	model.listener = [&] { model.three = "/listener"; };
	fails ([&] { register_paths (model, paths, accept); });
	g_assert_true (model.two == "/linux" && model.three == "/listener");
	model.listener = [&] {
		if (model.two != "/linux") throw std::runtime_error ("listener");
	};
	fails ([&] { register_paths (model, paths, accept); });
	g_assert_true (model.two == "/linux" && model.three == "/listener");
}

void
untrusted (Fixture& fixture, fs::path const& dir)
{
	Model model ("/retained", "/untouched");
	const auto& p = fixture.paths;
	auto refuse = [&] (ScanPaths const& paths) {
		fails ([&] { register_paths (model, paths, accept); });
		g_assert_true (!model.writes && model.two == "/retained" && model.three == "/untouched");
	};
	for (std::string bad : {"", "relative", "/untrusted", "/a:/b", "/a/../b", "/invalid\npath"}) {
		auto copy = p;
		copy.vst2 = bad;
		refuse (copy);
	}
	auto copy = p;
	copy.vst2 = p.vst3;
	refuse (copy);
	copy.vst3.clear ();
	copy.vst2.clear ();
	refuse (copy);
	copy = p;
	copy.wine = "/other/wine";
	refuse (copy);
	copy = p;
	copy.prefix = "/other/pfx";
	refuse (copy);
	copy = p;
	copy.root = "/other/Studio";
	refuse (copy);
	const auto cursor = fixture.base / "current.json";
	put (cursor, "{invalid");
	refuse (p);
	fixture.publish ();
	put (fixture.profile / "profile.json", "{}");
	refuse (p);
	fixture.publish ();
	fs::remove (cursor);
	put (dir / "copy.json", fixture.marker.dump ());
	fs::create_symlink (dir / "copy.json", cursor);
	refuse (p);
	fs::remove (cursor);
	fixture.publish ();
	fs::remove (p.vst2);
	refuse (p);
	fs::create_directory_symlink (dir, p.vst2);
	refuse (p);
	fs::remove (p.vst2);
	fs::create_directory (p.vst2);
	g_assert_cmpint (chmod (fixture.base.c_str (), 0755), ==, 0);
	refuse (p);
	g_assert_cmpint (chmod (fixture.base.c_str (), 0700), ==, 0);
	fixture.manifest["environment"]["WINEPREFIX"] = "/wrong";
	fixture.publish ();
	refuse (p);
}

void
tests (fs::path const& dir)
{
	const auto data = dir / "Данные & плагины";
	g_setenv ("HOME", dir.c_str (), true);
	g_setenv ("XDG_DATA_HOME", data.c_str (), true);
	Fixture fixture (data);
	migration (fixture, data);
	conflicts (fixture);
	untrusted (fixture, dir);

	Fixture only_three (data, false, true);
	const auto old = only_three.base.string () + "/rev-" + std::string (32, 'f') + vst2_suffix;
	Model model ("/keep:" + old, "/other");
	g_assert_true (register_paths (model, only_three.paths, accept) == Outcome::Applied);
	g_assert_true (model.two == "/keep" && model.three == "/other:" + only_three.paths.vst3);
	Fixture only_two (data, true, false, true);
	Model proton ("", "@default@");
	g_assert_true (register_paths (proton, only_two.paths, accept) == Outcome::Applied);
	g_assert_true (proton.two == only_two.paths.vst2 && proton.three == "@default@");
	only_two.manifest["proton"]["script"] = "/wrong/proton";
	only_two.publish ();
	fails ([&] { register_paths (proton, only_two.paths, accept); });

	g_unsetenv ("XDG_DATA_HOME");
	Fixture fallback (dir / ".local/share");
	Model home;
	g_assert_true (register_paths (home, fallback.paths, accept) == Outcome::Applied);
	g_setenv ("XDG_DATA_HOME", (dir / "$HOME").c_str (), true);
	Fixture variable (dir / "$HOME");
	fails ([&] { register_paths (home, variable.paths, accept); });
}
} // namespace

int
main ()
{
	char* base = g_dir_make_tmp ("dawlab-paths-XXXXXX", nullptr);
	g_assert_nonnull (base);
	tests (base);
	fs::remove_all (base);
	g_free (base);
	std::cout << "PASS  registration, migration, duplicates, cancellation, conflicts and profile checks\n";
}
