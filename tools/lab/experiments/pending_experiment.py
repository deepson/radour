# SPDX-License-Identifier: GPL-3.0-or-later
"""Run the isolated, Linux-only pending XML experiment against installed libardour.

The temporary executable uses a local copy of Session::save_state and the
original capture probe. No changes are made to application sources or binaries.
"""
import argparse
import ast
from collections import namedtuple
import csv
import math
from pathlib import Path
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[2]
sys.path.insert(0, str(HERE.parent / "perf"))
sys.dont_write_bytecode = True
import bench_stop as stop

COLUMNS = ("mode", "series") + stop.COLUMNS + ("write_us", "pending_calls")
AudioState = namedtuple("AudioState", "playlist ticks regions sources")


def replace_once(text, old, new):
    if text.count(old) != 1:
        raise RuntimeError(f"Source changed, please review this experiment before adapting {old!r}")
    return text.replace(old, new)


def isolated_source():
    text = (REPO / "libs/ardour/session_state.cc").read_text()
    preamble = text[:text.index("\nvoid\nSession::pre_engine_init")]
    function = text[text.index("\nint\nSession::save_state ("):text.index("\nint\nSession::recover_recordings (")]
    # Use the complete PBD tree for the legacy writer comparison. Activate
    # the production path for an additional independent recovery case.
    function = replace_once(function, "stream ? &blocks : nullptr",
                            "pending && pack_regions ? &blocks : nullptr")
    function = replace_once(function, "if (!(stream ? PendingXML::write_pending (tree, tmp_path, &blocks) : tree.write (tmp_path))) {", """
    (void)stream;
    const gint64 before_write = g_get_monotonic_time ();
    const bool success = pending && stream_pending ? PendingXML::write_pending (tree, tmp_path, &blocks) : tree.write (tmp_path);
    serialization_us = g_get_monotonic_time () - before_write;
    if (pending) ++pending_calls;
    if (!success) {""")
    probe = (HERE.parent / "perf/stop_probe.cc").read_text()
    probe = replace_once(probe, " << spent << std::endl;",
                         " << spent << ' ' << serialization_us << ' ' << pending_calls << std::endl;")
    probe = replace_once(probe, "SessionUtils::init ();", """
    pack_regions = g_file_test ("blocks", G_FILE_TEST_EXISTS);
    stream_pending = pack_regions || g_file_test ("stream", G_FILE_TEST_EXISTS);
    SessionUtils::init ();""")
    probe = replace_once(probe, "SessionUtils::unload_session (session);", """
    struct rusage usage {};
    if (!getrusage (RUSAGE_SELF, &usage)) std::cout << "PEAK_KIB " << usage.ru_maxrss << std::endl;
    if (!result && g_file_test ("recover", G_FILE_TEST_EXISTS)) std::_Exit (0);
    SessionUtils::unload_session (session);""")
    probe = replace_once(probe, "int result = 0;", """
    if (g_file_test ("faults", G_FILE_TEST_EXISTS)) {
        verify_failures (*session);
        std::_Exit (0);
    }
    int result = 0;""")
    return preamble + """
#include "session_pending.h"
#include "pending_failures.h"
#include <sys/resource.h>
static bool stream_pending = false;
static bool pack_regions = false;
static gint64 serialization_us = 0;
static int pending_calls = 0;
""" + function + probe


def build(work, *, probe_source=None):
    cpp = work / "native.cc"
    cpp.write_text(isolated_source() if probe_source is None else probe_source)
    cache = {}
    for line in (REPO / "build/c4che/_cache.py").read_text().splitlines():
        key, _, value = line.partition(" = ")
        if key in ("CXX", "CXXFLAGS", "DEFINES", "PREFIX") or key.startswith("INCLUDES_"):
            cache[key] = ast.literal_eval(value)
    prefix = Path(cache["PREFIX"])
    lib = prefix / "lib/ardour9"
    flags = cache["CXX"] + cache["CXXFLAGS"] + ["-Wno-deprecated-declarations", '-DPACKAGE="libardour"']
    flags += ["-D" + d for d in cache["DEFINES"]]
    inc = [str(HERE), "libs/ctrl-interface/control_protocol", "session_utils", "libs",
           "build/libs", "libs/ardour", "build/libs/ardour", "libs/pbd", "build/libs/pbd"]
    for folder in ("libs", "libs/tk"):
        inc.extend(str(p.relative_to(REPO)) for p in (REPO / folder).iterdir() if p.is_dir())
    for key, value in cache.items():
        if key.startswith("INCLUDES_"):
            inc.extend(value)
    flags += ["-I" + p for p in dict.fromkeys(inc)]
    libs = ["-L" + str(lib), "-Wl,-rpath-link," + str(lib), "-lpbd"]
    libs += subprocess.check_output(["pkg-config", "--libs", "glibmm-2.4", "giomm-2.4", "libxml-2.0"],
                                    text=True).split()
    native = [cpp, "build/session_utils/common.cc.1.o", "-lardour", "-levoral", "-ltemporal", "-lmidipp"]
    subprocess.run(flags + native + libs + ["-o", work / "native"], cwd=REPO, check=True)
    if probe_source is None:
        subprocess.run(flags + [HERE / "test_pending.cc"] + libs + ["-o", work / "check"], cwd=REPO, check=True)
    return prefix


def isolated_env(job, prefix):
    lib = prefix / "lib/ardour9"
    env = {"PATH": "/usr/bin:/bin", "LC_ALL": "C", "LANG": "C", "TZ": "UTC",
           "LD_LIBRARY_PATH": str(lib), "ARDOUR_DLL_PATH": str(lib), "VAMP_PATH": str(lib / "vamp"),
           "ARDOUR_CONFIG_PATH": str(prefix / "etc/ardour9"), "ARDOUR_DATA_PATH": str(prefix / "share/ardour9")}
    for key in ("HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_DATA_HOME",
                "XDG_STATE_HOME", "XDG_RUNTIME_DIR", "TMPDIR", "LV2_PATH",
                "LADSPA_PATH", "LXVST_PATH", "VST_PATH", "VST3_PATH"):
        directory = job / key
        directory.mkdir(mode=0o700, parents=True)
        env[key] = str(directory)
    return env


def run_capture(work, prefix, seed, job, n, repeats, mode, recover=False, *, fixture=stop.make_fixture,
                pbd_dir=None):
    if mode in ("stream", "blocks"):
        (job / mode).touch()
    if recover:
        (job / "recover").touch()
    session = job / "Base"
    fixture(seed, session, n)
    snapshot = session / "Base.ardour"
    if recover:
        original = snapshot.read_bytes()
    cmd = [work / "native", session, str(n), str(repeats), "1", "4096"]
    env = isolated_env(job, prefix)
    if pbd_dir is not None:
        env["LD_LIBRARY_PATH"] = f"{pbd_dir}:" + env["LD_LIBRARY_PATH"]
        libraries = subprocess.check_output(["ldd", cmd[0]], cwd=job, env=env, text=True)
        if not any(line.strip().startswith("libpbd.so.") and f"=> {pbd_dir}/libpbd.so." in line
                   for line in libraries.splitlines()):
            raise RuntimeError(f"Unable to confirm the PBD build in {pbd_dir}")
    proc = subprocess.run(cmd, cwd=job, env=env, text=True, capture_output=True,
                          timeout=max(120, repeats * 20))
    if proc.returncode or "[ERROR]" in proc.stdout:
        raise RuntimeError(f"Native probe exited with {proc.returncode}\n{proc.stdout}\n{proc.stderr}")
    if recover and snapshot.read_bytes() != original:
        raise RuntimeError("The capture probe overwrote the original session before recovery")
    rows = []
    for line in proc.stdout.splitlines():
        if line.startswith("PEAK_KIB "):
            print(f"{mode} / {n} regions, process peak RSS {int(line.split()[1])} KiB", flush=True)
        if line.startswith("TRIAL "):
            fields = line.split()[1:]
            if len(fields) != len(COLUMNS) - 2:
                raise RuntimeError("Bad timing row")
            row = dict(zip(COLUMNS[2:], map(int, fields)))
            if row["pending_calls"] != 2 * (row["trial"] + 1) or row["write_us"] <= 0:
                raise RuntimeError("The test function did not see both pending saves")
            rows.append(row)
    if [r["trial"] for r in rows] != list(range(repeats + 1)):
        raise RuntimeError("Incomplete trial sequence")
    return rows


def audio_state(path, expected_count):
    # Discard fade/automation subtrees as we go. Only playlist regions
    # count here, not the additional whole-file entries under Regions.
    regions, sources, playlists = {}, {}, set()
    stack = []
    playlist = active = ticks = None
    fields = ("name", "start", "length", "channels", "muted", "opaque", "scale-amplitude",
              "source-0", "source-1", "master-source-0", "master-source-1")
    for event, node in ET.iterparse(path, events=("start", "end")):
        if event == "start":
            stack.append(node.tag)
            if stack == ["Session", "Playlists", "Playlist"]:
                playlist = node.attrib["id"]
            continue
        attr = node.attrib
        if stack == ["Session", "TempoMap"]:
            ticks = int(attr["superclocks-per-second"])
        elif stack == ["Session", "Routes", "Route"] and attr["name"] == "Anna":
            active = attr["audio-playlist"]
        elif stack == ["Session", "Sources", "Source"]:
            sid = attr["id"]
            if sid in sources:
                raise RuntimeError(f"{path}: duplicate source {sid}")
            sources[sid] = (attr["name"], attr.get("channel"), attr.get("captured-for"))
        elif stack == ["Session", "Playlists", "Playlist", "Region"]:
            rid = attr["id"]
            playlists.add(playlist)
            if rid in regions or attr["channels"] != "2":
                raise RuntimeError(f"{path}: duplicate or non-stereo region {rid}")
            # Ardour stores both duration and timeline position in length.
            regions[rid] = {key: attr[key] for key in fields}
        node.clear()
        stack.pop()
    if not ticks or not active or playlists != {active} or len(regions) != expected_count:
        raise RuntimeError(f"{path}: expected Anna with {expected_count} regions, got {len(regions)}")
    for rid, region in regions.items():
        for channel in ("0", "1"):
            sid = region["source-" + channel]
            if sid not in sources or sid != region["master-source-" + channel]:
                raise RuntimeError(f"{path}: broken source {sid} in region {rid}")
    return AudioState(active, ticks, regions, sources)


def verify_regions(before, after):
    if before.playlist != after.playlist or before.ticks != after.ticks:
        raise RuntimeError("Changed playlist or timebase")
    for rid, region in before.regions.items():
        if after.regions.get(rid) != region:
            raise RuntimeError(f"Changed region {rid}: {region} -> {after.regions.get(rid)}")
        for channel in ("0", "1"):
            sid = region["source-" + channel]
            if before.sources[sid] != after.sources.get(sid):
                raise RuntimeError(f"Changed source {sid} in region {rid}")


def verify_captures(session, original, saved, rows):
    verify_regions(original, saved)
    lengths, files = [], set()
    for rid in saved.regions.keys() - original.regions.keys():
        region = saved.regions[rid]
        lengths.append(region["length"].split("@")[0])
        for channel in ("0", "1"):
            name, _, track = saved.sources[region["source-" + channel]]
            if track != "Anna" or name in files or Path(name).name != name:
                raise RuntimeError(f"Unexpected capture source {name} for {rid}")
            wav = session / "interchange/Base/audiofiles" / name
            if not wav.is_file() or wav.stat().st_size <= 1024:
                raise RuntimeError(f"Empty capture {name}")
            files.add(name)
    expected = [f"a{row['frames'] * saved.ticks // stop.test_pcm.RATE}" for row in rows]
    if sorted(lengths) != sorted(expected):
        raise RuntimeError(f"Capture lengths {lengths} do not match the probe {expected}")


def verify(work, prefix, seed, count):
    with tempfile.TemporaryDirectory(dir=work) as tmp:
        job = Path(tmp)
        (job / "stream").touch()
        (job / "faults").touch()
        stop.make_fixture(seed, job / "Base", 10)
        proc = subprocess.run([work / "native", job / "Base", "10", "1", "1", "4096"],
                              cwd=job, env=isolated_env(job, prefix), text=True,
                              capture_output=True, timeout=60, check=True)
        if "PASS save failures" not in proc.stdout:
            raise RuntimeError(proc.stdout + proc.stderr)
        print("PASS save failures preserved previous state and recording log", flush=True)

    # A fresh stock CLI process reads the pending file without seeing any of
    # the experimental code. Normal shutdown would delete the recovery file.
    cases = [("dom", count), ("stream", 10)]
    if count != 10:
        cases.append(("stream", count))
    cases.append(("blocks", max(128, count)))
    for mode, n in cases:
        with tempfile.TemporaryDirectory(dir=work) as tmp:
            job = Path(tmp)
            rows = run_capture(work, prefix, seed, job, n, 1, mode, recover=True)
            session = job / "Base"
            snapshot, pending = session / "Base.ardour", session / "Base.pending"
            if mode == "dom":
                subprocess.run([work / "check", job, pending], cwd=job, env=isolated_env(job / "check", prefix),
                               check=True, timeout=120)
                continue
            original = audio_state(snapshot, n)
            saved = audio_state(pending, n + 2)
            verify_captures(session, original, saved, rows)
            lua = job / "reopen.lua"
            lua.write_text(f"""assert(load_session(arg[1], 'Base'))
local track = Session:route_by_name('Anna'):to_track()
assert(track:playlist():n_regions() == {n + 2})
assert(Session:save_state('') == 0)
close_session()
print('RECOVERY_OK')
""")
            log = stop.test_pcm.run(job / "reader", prefix / "bin/ardour9-lua", lua, session)
            if "RECOVERY_OK" not in log.splitlines() or pending.exists():
                raise RuntimeError(f"Recovery failed for {n} + 2 regions\n{log}")
            restored = audio_state(snapshot, n + 2)
            verify_regions(saved, restored)
            print(f"PASS {mode} recovery: {n} + 2 stereo regions and their sources", flush=True)


def report(rows):
    print("mode | p50/p95/max (ms) | write | pending save | stop through save | arm")
    for mode in ("dom", "stream", "blocks", "control", "candidate"):
        subset = [r for r in rows if r["mode"] == mode and int(r["trial"])]
        if not subset:
            continue
        def triple(key):
            values = sorted(int(r[key]) / 1000 for r in subset)
            return "/".join(f"{values[math.ceil(q * len(values)) - 1]:.2f}" for q in (0.50, 0.95, 1))
        print(mode, *(triple(key) for key in ("write_us", "save_us", "total_us", "arm_us")))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--scratch", type=Path, help="existing work directory, preferably tmpfs")
    parser.add_argument("--regions", type=int, default=10000)
    parser.add_argument("--repeats", type=int, default=10, help="measured captures per series")
    parser.add_argument("--csv", type=Path, help="new file for raw microsecond timings")
    parser.add_argument("--report", type=Path, help="only summarize a previous CSV")
    parser.add_argument("--check-only", action="store_true", help="run differential, fault and recovery tests only")
    compare = parser.add_mutually_exclusive_group()
    compare.add_argument("--compare-regions", action="store_true",
                         help="compare two stream writers, retaining all regions or encoding per playlist")
    compare.add_argument("--compare-pbd", type=Path, metavar="OLD_PBD_DIR",
                         help="benchmark a trusted, ABI-compatible PBD build against the installed one")
    args = parser.parse_args()
    if args.report:
        with args.report.open(newline="") as fp:
            report(list(csv.DictReader(fp)))
        return
    if not 1 <= args.regions <= 10000 or not 1 <= args.repeats <= 100:
        parser.error("Use 1–10000 initial regions and 1–100 measured captures")
    with tempfile.TemporaryDirectory(prefix="pending-xml-", dir=args.scratch) as tmp:
        work = Path(tmp).resolve()
        prefix = build(work)
        seed = stop.test_pcm.seed_session(work, prefix / "bin", stop.test_pcm.reference_audio()["24"])
        verify(work, prefix, seed, args.regions)
        if args.check_only:
            return
        rows = []
        with (args.csv or work / "samples.csv").open("x", newline="") as fp:
            writer = csv.DictWriter(fp, fieldnames=COLUMNS, lineterminator="\n")
            writer.writeheader()
            a, b = ("stream", "blocks") if args.compare_regions else ("dom", "stream")
            libraries = {}
            if args.compare_pbd:
                a, b = "control", "candidate"
                libraries = {a: args.compare_pbd.resolve(strict=True), b: prefix / "lib/ardour9"}
                if libraries[a].samefile(libraries[b]):
                    parser.error("Choose a separate directory for the baseline library")
            for series, mode in enumerate((a, b, b, a)):
                print(f"Series {series + 1} of 4 ({mode})", flush=True)
                with tempfile.TemporaryDirectory(dir=work) as job:
                    for row in run_capture(work, prefix, seed, Path(job), args.regions, args.repeats,
                                           "blocks" if libraries else mode, pbd_dir=libraries.get(mode)):
                        entry = dict(row, mode=mode, series=series)
                        writer.writerow(entry)
                        rows.append(entry)
                    fp.flush()
        report(rows)


if __name__ == "__main__":
    main()
