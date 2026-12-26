// SPDX-License-Identifier: GPL-3.0-or-later
// Build only this translation unit and lab_plugin_policy.cc. The mock
// below is a temporary Python script, with no GUI, Wine or plugin loader.
#define DAWLAB_TEST_SCAN_DIALOG
#include "lab_scan_windows.cc"

#include <atomic>
#include <fstream>
#include <iostream>

namespace {
using namespace DAWLab;

void
put (fs::path const& path, std::string const& content)
{
	fs::create_directories (path.parent_path ());
	std::ofstream out (path);
	out << content;
	out.close ();
	g_assert_true (out.good ());
}

std::string
read_file (fs::path const& path)
{
	std::ifstream in (path);
	g_assert_true (in.good ());
	return {std::istreambuf_iterator<char> (in), std::istreambuf_iterator<char> ()};
}

template<class Predicate>
void
until (Predicate done)
{
	const auto end = g_get_monotonic_time () + 5000000;
	while (!done ()) {
		g_assert_true (g_get_monotonic_time () < end);
		g_main_context_iteration (nullptr, false);
		g_usleep (1000);
	}
}

void
complete (std::shared_ptr<Controller> const& ui, bool sync = false, gint64 limit = 3000)
{
	g_assert_true (ui->begin (sync, limit));
	g_assert_false (ui->begin (true));
	g_assert_false (ui->begin (false));
	g_assert_true (ui->report.vst2.empty () && ui->report.vst3.empty ());
	until ([&] { return !ui->pending; });
}

void
reaped (fs::path const& file)
{
	const int pid = std::stoi (read_file (file));
	g_assert_cmpint (pid, >, 0);
	int status;
	const int rc = waitpid (pid, &status, WNOHANG);
	g_assert_true (rc == -1 && errno == ECHILD);
}

constexpr char mock[] = R"PY(#!/usr/bin/python3 -I
import json, os, signal, sys
from pathlib import Path
here = Path(__file__).parent
root = here.parent.parent
mode = (here / "mode").read_text()
(here / "args").write_text(json.dumps(sys.argv[1:]))
assert "WINEPREFIX" not in os.environ and "DISPLAY" not in os.environ
assert os.environ["PATH"] == "/usr/bin:/bin"
if mode == "hang":
    (here / "pid").write_text(str(os.getpid()))
    signal.pause()
if mode == "large":
    print("x" * 300000)
    sys.exit(0)
if mode == "bad":
    print('{"broken":')
    sys.exit(0)
if mode == "missing":
    print('{"schema":1,"ok":true}')
    sys.exit(0)
sync = "--sync" in sys.argv
data = Path(os.environ["XDG_DATA_HOME"])
def arg(name, default):
    return sys.argv[sys.argv.index(name)+1] if name in sys.argv else str(default)
wine = arg("--wine", root / "runtime/wine/bin/wine")
pfx = arg("--prefix", data / "dawlab9/windows/default/pfx")
profile = str(data / "dawlab9/windows/scan/mock" / ("rev-new" if sync and mode != "error" else "rev-old"))
empty = mode == "empty"
failed = mode in ("error", "stale")
active = not empty and mode != "stale"
scan = {"vst2":profile + "/home/.vst/yabridge"} if active else {}
if sync and not failed:
    scan["vst3"] = profile + "/home/.vst3/yabridge"
sources = {"vst2":[], "vst3":[]}
if not empty:
    sources = {"vst2":[pfx + "/drive_c/VST2"], "vst3":[pfx + "/drive_c/VST3"]}
reply = dict(schema=1, root=str(root), prefix=pfx, wine=wine, dry_run=not sync, ok=not failed,
             activated=sync and not failed, plugins=len(scan), candidates=0 if empty else 2,
             profile=profile if active else None, scan=scan, sources=sources)
if active:
    reply["sha256"] = "b" * 64
if failed:
    reply["error"] = "Mock failure"
if mode == "redirect":
    scan["vst2"] = "/outside"
if mode == "other":
    reply["prefix"] = "/other"
if mode == "incomplete":
    reply["plugins"] = 1
if mode == "wrong-mode":
    reply["dry_run"] = sync
if mode == "warning":
    reply["warning"] = "Mock warning"
print(json.dumps(reply))
sys.exit(int(failed or mode == "wrong-exit"))
)PY";

void
pair_tests (const fs::path& base, const fs::path& dll, const fs::path& config, const std::string& ini)
{
	bool refused = false;
	try { pair_defaults (); } catch (const std::runtime_error&) { refused = true; }
	g_assert_true (refused); // an active Windows revision cannot be layered
	g_unsetenv ("DAWLAB_WINDOWS_DATA_HOME");
	g_setenv ("XDG_CACHE_HOME", (base / "test cache").c_str (), true);
	const auto helper = dll / "dawlab-pair-windows";
	const auto records = dll / "pair-commands";
	put (helper, R"PY(#!/usr/bin/python3 -IB
import json, os, sys, time
from pathlib import Path
here = Path(__file__).parent
command = sys.argv[1:]
assert command[:6:2] == ["--wine", "--prefix", "--prefix"]
assert Path(os.environ["XDG_CACHE_HOME"]) == Path(os.environ["HOME"]) / "test cache"
with (here / "pair-commands").open("a") as out:
    print(json.dumps(command), file=out)
if command[6:]:
    assert command[6:] == ["--launch", "--confirm-sha256", "d" * 64]
    (here / "pair-pid").write_text(str(os.getpid()))
    end = time.monotonic() + 4
    while not (here / "release").exists():
        assert time.monotonic() < end
        time.sleep(.02)
    (here / "pair-done").touch()
    sys.exit(0)
assert "WINEPREFIX" not in os.environ
profiles = [dict(prefix=p, revision=str(i)*64,
                 modules=[dict(dll=p + "/drive_c/Вход.DLL", ids=[i, 4294967295-i])])
            for i, p in enumerate(command[3:6:2], 1)]
print(json.dumps(dict(schema=1, ok=True, dry_run=True, mode="paired-vst2",
                      root=str(here.parent.parent), profiles=profiles,
                      runtime=dict(WINELOADER=command[1]), sha256="d"*64)))
)PY");
	g_assert_cmpint (chmod (helper.c_str (), 0700), ==, 0);
	auto ui = std::make_shared<PairController> ();
	const std::string first = ui->selected.first;
	const std::string second = (base / "Второй '$HOME' & пробел").string ();
	const auto hash = std::string (64, 'd');
	g_assert_true (first == "/opt/Prefix" && ui->selected.wine == "/opt/My Wine/bin/wine");
	g_assert_false (ui->begin ());
	ui->choose (first, first);
	g_assert_false (ui->begin ());
	ui->choose (first, first + "/inside");
	g_assert_false (ui->begin ());
	ui->choose (first, second);
	g_assert_false (ui->begin (hash));
	g_assert_false (fs::exists (records));
	g_assert_true (ui->begin ());
	g_assert_false (ui->begin ());
	until ([&] { return !ui->pending; });
	g_assert_true (ui->report.digest == hash);
	g_assert_true (ui->report.details.find ("VST2 ID  2  4294967293") != std::string::npos);
	g_assert_false (ui->begin (std::string (64, 'e')));
	ui->choose (second, first);
	g_assert_true (ui->report.digest.empty ());
	g_assert_false (ui->begin (hash));
	const Strings read {"--wine", ui->selected.wine, "--prefix", first, "--prefix", second};
	g_assert_true (Json::parse (read_file (records)) == read);
	auto preview = [&] {
		g_assert_true (ui->begin ());
		until ([&] { return !ui->pending; });
		g_assert_true (ui->report.digest == hash);
	};
	preview ();
	auto stale = ini;
	stale.replace (stale.find ("/opt/My Wine/bin/wine"), std::string ("/opt/My Wine/bin/wine").size (), "/elsewhere/wine");
	put (config, stale);
	g_assert_false (ui->begin (hash));
	g_assert_true (ui->report.digest.empty ());
	put (config, ini);
	preview ();
	g_assert_true (ui->begin (hash));
	g_assert_false (ui->begin (hash));
	until ([&] { return !ui->pending && fs::exists (dll / "pair-pid"); });
	g_assert_true (ui->report.digest.empty ());
	g_assert_false (ui->begin (hash));
	ui->close ();
	ui.reset ();
	put (dll / "release", "ok");
	until ([&] { return fs::exists (dll / "pair-done"); });
	until ([&] { return !fs::exists (fs::path ("/proc") / read_file (dll / "pair-pid")); });
	std::ifstream lines (records);
	std::string line;
	auto reversed = read;
	std::swap (reversed[3], reversed[5]);
	auto launch = reversed;
	launch.insert (launch.end (), {"--launch", "--confirm-sha256", hash});
	for (const auto& args : {read, reversed, reversed, launch}) {
		g_assert_true (std::getline (lines, line) && Json::parse (line) == args);
	}
	g_assert_false (std::getline (lines, line));
	g_assert_true (read_file (config) == ini);

	auto target = pair_defaults ();
	target.second = second;
	auto profile = [&] (const std::string& prefix, int id) {
		return Json {{"prefix", prefix}, {"revision", hash},
		             {"modules", {{{"dll", prefix + "/drive_c/x.dll"}, {"ids", {id}}}}}};
	};
	Json good {{"schema", 1}, {"ok", true}, {"dry_run", true}, {"mode", "paired-vst2"},
	           {"root", target.root}, {"sha256", hash}, {"runtime", {{"WINELOADER", target.wine}}},
	           {"profiles", {profile (first, 1), profile (second, 2)}}};
	g_assert_true (pair_report (target, 0, good.dump ()).digest == hash);
	auto reject = [&] (auto change) {
		auto bad = good;
		change (bad);
		try { pair_report (target, 0, bad.dump ()); } catch (const std::exception&) { return; }
		g_assert_not_reached ();
	};
	reject ([] (Json& j) { j["profiles"][1]["modules"][0]["ids"] = {1}; });
	reject ([] (Json& j) { j["profiles"][1]["modules"][0]["ids"] = {0}; });
	reject ([] (Json& j) { j["profiles"][1]["modules"][0]["ids"] = {0x100000000ULL}; });
	reject ([] (Json& j) { j["profiles"][1]["prefix"] = "/foreign"; });
	reject ([] (Json& j) { j["profiles"][1]["modules"][0]["dll"] = "/foreign/x.dll"; });
	reject ([&] (Json& j) { j["profiles"][1]["modules"][0]["dll"] = second + "/drive_c/x.vst3"; });
	reject ([] (Json& j) { j["runtime"]["WINEPREFIX"] = "/single"; });
	reject ([] (Json& j) { j["dry_run"] = false; });
	reject ([] (Json& j) { j["mode"] = "vst3"; });
	reject ([] (Json& j) { j["sha256"] = "wrong"; });
}

void
tests (fs::path const& base, fs::path const& scanner)
{
	auto* main_thread = g_thread_self ();
	const auto dll = base / "Studio '$(echo x)'/lib/ardour9";
	const auto helper = dll / "dawlab-scan-windows";
	const auto mode = dll / "mode";
	const auto pid = dll / "pid";
	const auto config = base / "config/dawlab9/plugin-hosts.ini";
	const auto data = base / "Данные & пути";
	g_setenv ("HOME", base.c_str (), true);
	g_setenv ("XDG_CONFIG_HOME", (base / "config").c_str (), true);
	g_setenv ("XDG_DATA_HOME", (base / "per-revision").c_str (), true);
	g_setenv ("DAWLAB_WINDOWS_DATA_HOME", data.c_str (), true);
	g_setenv ("ARDOUR_DLL_PATH", dll.c_str (), true);
	g_setenv ("WINEPREFIX", "/should-not-inherit", true);
	const PluginPolicy::Key global {"", ""};
	auto ui = std::make_shared<Controller> (global);
	g_assert_true (ui->plan.prefix == data / "dawlab9/windows/default/pfx");
	g_assert_true (ui->plan.wine == dll.parent_path ().parent_path () / "runtime/wine/bin/wine");
	g_assert_false (ui->begin (true));
	g_assert_false (fs::exists (helper));
	complete (ui);
	g_assert_false (ui->report.allow_sync);
	g_assert_true (ui->report.status.find ("dawlab-scan-windows") != std::string::npos);

	// Only read-only discovery against a synthetic prefix. The installed
	// sync helper does not exist in this isolated installation.
	put (helper, read_file (scanner));
	g_assert_cmpint (chmod (helper.c_str (), 0700), ==, 0);
	put (fs::path (ui->plan.prefix) / "drive_c/VstPlugins/Test.dll", "inert");
	complete (ui);
	g_assert_true (ui->report.allow_sync);
	g_assert_true (ui->report.details.find ("кандидатов — 1") != std::string::npos);
	g_assert_false (fs::exists (data / "dawlab9/windows/scan"));

	put (helper, mock);
	put (mode, "ok");
	g_assert_cmpint (chmod (helper.c_str (), 0600), ==, 0);
	complete (ui);
	g_assert_false (fs::exists (dll / "args"));
	g_assert_cmpint (chmod (helper.c_str (), 0700), ==, 0);
	complete (ui);
	g_assert_true (Json::parse (read_file (dll / "args")).empty ());
	g_assert_true (ui->report.allow_sync);
	g_assert_false (ui->report.vst2.empty ());
	g_assert_true (ui->report.vst3.empty ());

	const std::string ini =
	    "[Policy]\nversion=1\ngeneration=00acb062-c023-438e-834a-e791c5769222\n"
	    "[Defaults]\nhost=Auto\nwine=/opt/My Wine/bin/wine\nprefix=/opt/Prefix\ndxvk=false\nvkd3d=false\n"
	    "[Plugin Windows_VST MTIz]\nprefix=/opt/Другой $HOME & ; $(echo x)\n"
	    "[Plugin VST3 MTIz]\nwine=\n";
	put (config, ini);
	g_assert_false (ui->begin (true)); // Never sync settings changed since preview.
	g_assert_true (ui->plan.prefix == "/opt/Prefix");
	g_assert_false (ui->report.allow_sync);
	g_assert_true (Json::parse (read_file (dll / "args")).empty ());
	g_assert_false (load_plan ({"VST3", "123"}).custom_wine);
	// A completed installer owns its one-time paths even if preferences
	// changed. Neither the invitation nor the dialog authorizes discovery.
	InstalledWindowsProfile installed {dll.parent_path ().parent_path ().string (), data.string (),
	                                   "/opt/Разовый Wine/wine", "/opt/Префикс & (1)"};
	auto after = std::make_shared<Controller> (global, installed);
	const Strings chosen {"--prefix", installed.prefix, "--wine", installed.wine};
	installed.wine = "/other/wine";
	installed.prefix.clear ();
	g_assert_false (after->begin (true));
	g_assert_false (after->begin (false, 0, "remember"));
	g_assert_true (Json::parse (read_file (dll / "args")).empty ());
	complete (after);
	g_assert_true (Json::parse (read_file (dll / "args")) == chosen);
	g_assert_true (after->report.allow_sync && !after->report.can_register);
	g_assert_true (read_file (config) == ini && !fs::exists (dll / "confirmed"));
	const auto elsewhere = base / "Another data home";
	g_setenv ("DAWLAB_WINDOWS_DATA_HOME", elsewhere.c_str (), true);
	g_assert_false (after->begin (true));
	g_assert_true (after->report.status.find ("каталог данных") != std::string::npos);
	g_assert_true (Json::parse (read_file (dll / "args")) == chosen);
	g_setenv ("DAWLAB_WINDOWS_DATA_HOME", data.c_str (), true);
	g_assert_false (after->begin (true));
	complete (after);
	complete (after, true);
	auto activate = chosen;
	activate.push_back ("--sync");
	g_assert_true (Json::parse (read_file (dll / "args")) == activate);
	after->close ();
	g_assert_false (after->begin (false));
	g_assert_true (read_file (config) == ini && !fs::exists (dll / "confirmed"));
	auto per = std::make_shared<Controller> (PluginPolicy::Key {"Windows_VST", "123"});
	const Strings args {"--prefix", "/opt/Другой $HOME & ; $(echo x)", "--wine", "/opt/My Wine/bin/wine"};
	auto full = args;
	full.insert (full.begin (), helper.string ());
	g_assert_true (per->plan.command (false) == full);
	int renders = 0;
	per->render = [&] {
		g_assert_true (g_thread_self () == main_thread);
		++renders;
	};
	complete (per);
	g_assert_true (Json::parse (read_file (dll / "args")) == args);
	put (mode, "warning");
	complete (per, true);
	auto sync_args = args;
	sync_args.push_back ("--sync");
	g_assert_true (Json::parse (read_file (dll / "args")) == sync_args);
	g_assert_true (per->report.vst2.find ("rev-new/home/.vst/yabridge") != std::string::npos);
	g_assert_true (per->report.vst3.find ("rev-new/home/.vst3/yabridge") != std::string::npos);
	g_assert_true (per->report.details.find ("Mock warning") != std::string::npos);
	g_assert_true (per->report.can_register);
	gchar** argv = nullptr;
	g_assert_true (g_shell_parse_argv (per->report.launch_command.c_str (), nullptr, &argv, nullptr));
	Strings actual;
	for (auto** word = argv; *word; ++word) actual.push_back (*word);
	g_strfreev (argv);
	const Strings expected {(dll / "dawlab-launch-windows").string (), "--wine", args[3],
	                        "--prefix", args[1], "--launch", "--confirm-sha256", std::string (64, 'b')};
	g_assert_true (actual == expected);
	g_assert_false (per->begin (true));
	g_assert_cmpint (renders, ==, 4);

	// Startup selection must never open the application from the plugin dialog.
	const auto remember = dll / "dawlab-remember-windows";
	put (remember, R"PY(#!/usr/bin/python3 -I
import json, os, sys
from pathlib import Path
here = Path(__file__).parent
config = Path(os.environ["XDG_CONFIG_HOME"])
assert config == Path(os.environ["HOME"]) / "config"
assert Path(os.environ["XDG_DATA_HOME"]) == config.parent / "Данные & пути"
assert not os.getenv("WINEPREFIX")
record = here / "confirmed"
action = sys.argv[1][2:]
assert action in ("remember", "forget", "status")
if action == "remember":
    assert sys.argv[2::2] == ["--wine", "--prefix", "--confirm-sha256"]
    assert sys.argv[7] == "b"*64
    record.write_text(json.dumps(dict(wine=sys.argv[3], prefix=sys.argv[5], sha256=sys.argv[7])))
elif action == "forget":
    record.unlink()
reply = dict(schema=1, action=action, root=str(here.parent.parent), remembered=record.exists(), valid=record.exists(), ok=True)
if record.exists():
    reply.update(json.loads(record.read_text()), profile="/rev-test")
print(json.dumps(reply))
)PY");
	g_assert_cmpint (chmod (remember.c_str (), 0700), ==, 0);
	g_assert_false (per->begin (false, 0, "resume"));
	for (std::string const action : {"remember", "status", "forget"}) {
		g_assert_true (per->begin (false, 3000, action));
		g_assert_false (per->begin (false, 0, "forget"));
		until ([&] { return !per->pending; });
		g_assert_false (per->report.can_register);
		g_assert_false (per->begin (false, 0, "remember"));
		if (action == "forget") {
			g_assert_true (per->report.status.find ("Обычный запуск") == 0);
		} else {
			g_assert_true (per->report.details.find (args[1]) != std::string::npos);
			g_assert_true (per->report.details.find (args[3]) != std::string::npos);
		}
	}

	for (auto bad : {"empty", "large", "bad", "missing", "redirect", "other", "wrong-mode", "wrong-exit"}) {
		put (mode, bad);
		complete (per);
		g_assert_false (per->report.allow_sync);
		g_assert_true (per->report.vst2.empty () && per->report.vst3.empty ());
		g_assert_false (per->report.status.empty ());
	}
	put (mode, "stale");
	complete (per);
	g_assert_true (per->report.allow_sync);
	g_assert_true (per->report.details.find ("Mock failure") != std::string::npos);
	put (mode, "error");
	complete (per, true);
	g_assert_false (per->report.allow_sync);
	g_assert_true (per->report.vst2.find ("rev-old") != std::string::npos);
	g_assert_false (per->report.can_register);
	g_assert_true (per->report.launch_command.empty ());
	put (mode, "ok");
	complete (per);
	put (mode, "incomplete");
	complete (per, true);
	g_assert_true (per->report.vst2.empty ());

	put (mode, "hang");
	complete (per, false, 700);
	g_assert_true (per->report.status.find ("истекло") != std::string::npos);
	reaped (pid);
	fs::remove (pid);
	put (mode, "ok");
	complete (per);
	g_assert_true (per->report.allow_sync);
	put (mode, "hang");
	g_assert_true (per->begin (true));
	until ([&] { return fs::exists (pid) && fs::file_size (pid) > 0; });
	const int before = renders;
	std::atomic<bool> released {false};
	g_object_weak_ref (G_OBJECT (per->pending), [] (gpointer p, GObject*) {
		static_cast<std::atomic<bool>*> (p)->store (true);
	}, &released);
	per.reset ();
	until ([&] { return released.load (); });
	reaped (pid);
	g_assert_cmpint (renders, ==, before);
	g_assert_true (read_file (config) == ini);
	g_assert_cmpstr (g_getenv ("WINEPREFIX"), ==, "/should-not-inherit");
	pair_tests (base, dll, config, ini);
	put (config, "invalid");
	g_assert_false (ui->begin (false));
	g_assert_false (ui->report.allow_sync);
	ui->close ();
	g_assert_false (ui->begin (false));
}
} // namespace

int
main (int argc, char** argv)
{
	g_assert_cmpint (argc, ==, 2);
	char* dir = g_dir_make_tmp ("dawlab-scan-dialog-XXXXXX", nullptr);
	g_assert_nonnull (dir);
	tests (dir, argv[1]);
	fs::remove_all (dir);
	g_free (dir);
	std::cout << "PASS  scan preview, policy, argv, sync, errors, cancellation and confirmed VST2 pair\n";
}
