#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Repeated failed Take creation on Linux against a matching local Waf checkout.

For the full host run test_live.py --commit fail-orphans --takes 20. The
private shim observes live registries during publication, including empty
objects omitted by session XML. No change to the host or installed libraries.

For the narrower libardour removal control run this file with --build-root
CHECKOUT [--keep-under DIR]. That control uses only Dummy and deliberately
repeats Session::remove_routes with the same cleanup witness as the host.
Use --expect-retained for the negative control without cleanup. Neither certifies command-owner cleanup.
"""
import argparse
import ast
import json
import os
from pathlib import Path
import resource
import shutil
import subprocess
import sys
import tempfile
import time
import xml.etree.ElementTree as ET

HERE = Path(__file__).resolve().parent


def require(ok, message):
    if not ok:
        raise ValueError(message)


def observe(case, label):
    path = case / f"{label}.json"
    require(path.is_file(), f"Missing registry observation {label}")
    state = json.loads(path.read_text())
    require(set(state) == {"tracks", "sources", "used", "unused"}, f"Invalid observation {label}")
    require(not state["used"].keys() & state["unused"].keys(), "Playlist appeared in both registries")
    return state


def take(before, state):
    """The extra armed track must have its own empty playlist and writer."""
    added, = state["tracks"].keys() - before["tracks"].keys()
    item = state["tracks"][added]
    playlist, source = item["playlist"], item["writer"]
    require(item["armed"] and not state["used"][playlist]["regions"] and state["sources"][source]["empty"],
            f"Missing temporary arm {item}")
    require(playlist not in before["used"] and playlist not in before["unused"] and source not in before["sources"],
            "Temporary allocation reused a pre-existing object")
    names = (item["name"], state["used"][playlist]["name"], Path(state["sources"][source]["path"]).name)
    return (added, playlist, source), names


def audit(case, count, expect_retained=False):
    before = observe(case, "baseline")
    settled = observe(case, "settled")
    ids = set()
    for i in range(count):
        triple, names = take(before, observe(case, f"attempt-{i}"))
        if i == 0:
            initial = names
        ids.add(triple)
    require(len(ids) == count and all(len(set(column)) == count for column in zip(*ids)),
            "A failed allocation was reused")
    success, final = take(before, observe(case, "success"))
    require(settled["tracks"] == before["tracks"], "Initial tracks, playlists or write sources changed")
    for kind in ("used", "unused", "sources"):
        require(all(settled[kind].get(k) == v for k, v in before[kind].items()), f"Lost pre-existing {kind}")
    extra = {key: set(settled[key]) - set(before[key]) for key in ("used", "unused", "sources")}
    tracks, playlists, writers = map(set, zip(*ids))
    retained = [len(extra["used"] & playlists), len(extra["unused"] & playlists), len(extra["sources"] & writers)]
    require(all(settled["sources"][k]["empty"] for k in extra["sources"]), "Failed start wrote an audio source")
    require(all(not settled[kind][k]["regions"] for kind in ("used", "unused") for k in extra[kind]),
            "Failed start added a region to a hidden playlist")
    print(f"REGISTRY attempts={count} retained failed IDs in used/unused/sources={retained} "
          f"total additions={[len(v) for v in extra.values()]} first={initial} retry={final}", flush=True)

    # Check what actually reached disk, even when the in-memory registry grew.
    root = ET.parse(case / "Base/Base.ardour").getroot()
    routes = {r.attrib["id"]: r for r in root.findall("Routes/Route")}
    lists = {p.attrib["id"]: p for key in ("Playlists", "UnusedPlaylists") for p in root.findall(f"{key}/Playlist")}
    sources = {s.attrib["id"]: s for s in root.findall("Sources/Source")}
    require(not (tracks & routes.keys() or playlists & lists.keys() or writers & sources.keys()),
            "Failed allocation reached saved session")
    route, playlist, source = success
    region, = lists[playlist].findall("Region")
    require(routes[route].get("audio-playlist") == playlist and region.get("source-0") == source
            and sources[source].get("name") == final[2], "Successful retry source or playlist missing")
    path = case / "Base/interchange/Base/audiofiles" / final[2]
    require(path.stat().st_size > 512, "Retry has no audio")
    if expect_retained:
        require(extra == {"used": set(), "unused": playlists, "sources": writers}
                and final[1] != initial[1] and final[2] != initial[2], "Removal control did not reproduce growth")
    else:
        require(not any(extra.values()), "Failed temporary allocations survived rollback")
        require(initial == final, "Retry changed names despite clean registries")


def compile_shim(root, fixture, target):
    """Only fail-orphans needs the matching C++ ABI. Do not rebuild Waf."""
    cache = {}
    for line in (root / "build/c4che/_cache.py").read_text().splitlines():
        key, _, value = line.partition(" = ")
        if key in ("CXX", "CXXFLAGS", "DEFINES") or key.startswith("INCLUDES_"):
            cache[key] = ast.literal_eval(value)
    includes = []
    for base in (root / "libs", root / "build/libs"):
        includes.append(base)
        for folder in (base, base / "ctrl-interface"):
            if folder.exists():
                includes.extend(p for p in folder.iterdir() if p.is_dir())
    for key, value in cache.items():
        if key.startswith("INCLUDES_"):
            includes.extend(value)
    flags = cache["CXX"] + cache["CXXFLAGS"] + ["-O1", "-fPIC", "-shared", "-Wno-deprecated-declarations",
                                                "-pthread", "-DTEST_ORPHANS"]
    flags += ["-D" + d for d in cache["DEFINES"]] + ["-I" + str(p) for p in dict.fromkeys(includes)]
    subprocess.run(flags + [fixture, "-o", target, "-ldl"], check=True, cwd=target.parent)


def run_host(peer, quantum, count):
    """Invoked only by the isolated test_live.py runner."""
    case = Path("/test")
    folder = case / "Base"
    path = folder / "Base.ardour"
    journal = folder / ".dawlab-recording.json"
    fault = case / "reject-pending"
    sample = case / "observe-orphans"
    report = case / "orphan-state.json"
    require(not Path("/dev/snd").exists() and os.environ["XDG_RUNTIME_DIR"] == "/test/runtime", "Not isolated")
    host = peer(path, "--live", fault=True)
    call = host.call
    port, = call("live.ports")["inputs"]

    def measured(label, *args, error=None):
        require(not report.exists(), "Stale diagnostic")
        sample.touch(exist_ok=False)
        reply = call(*args, error=error)
        require(not sample.exists() and report.is_file(), f"Observer missed {label}")
        report.rename(case / f"{label}.json")
        return reply

    def files():
        return {p.name: p.read_bytes() for p in (folder / "interchange/Base/audiofiles").iterdir() if p.is_file()}

    def registries():
        root = ET.parse(path).getroot()
        return [sorted(item.attrib["id"] for item in root.findall(key))
                for key in ("Routes/Route", "Playlists/Playlist", "UnusedPlaylists/Playlist", "Sources/Source")]

    start = 12013
    call("transport.seek", start)
    state = measured("baseline", "session.save")
    require(not state["dirty"] and state["block_size"] == quantum, "Invalid clean baseline")
    original = path.read_bytes()
    media = files()
    saved_ids = registries()
    rows = call("session.regions")
    auto_play = not state["transport"]["auto_play"]
    for i in range(count):
        if i == count // 2:
            state = call("transport.auto_play", auto_play)
            require(state["dirty"] and state["transport"]["auto_play"] == auto_play, "Missing real unsaved edit")
        revision = host.rev
        fault.touch(exist_ok=False)
        measured(f"attempt-{i}", "take.start", port, 0, error="record_checkpoint_failed")
        require(not fault.exists(), "Did not fail pending publication")
        current = call("session.snapshot")
        status = current["transport"]
        require(status["stopped"] and not status["recording"] and not status["record_enabled"]
                and status["sample"] == start, f"Transport changed on failure {i}")
        require(host.rev == revision and current["tracks"] == state["tracks"] and call("session.regions") == rows
                and current["dirty"] == state["dirty"] and status["auto_play"] == state["transport"]["auto_play"],
                f"Session state changed on failure {i}")
        require(path.read_bytes() == original and not any(p.exists() or p.is_symlink() for p in
                (journal, folder / "Base.pending", folder / "Base.reclog", folder / "Base.tmp")),
                f"File or recovery state changed on failure {i}")

    call("transport.stop")
    # Retire pending graph work before looking for sustained growth.
    deadline = time.monotonic() + 4
    while True:
        ports = subprocess.check_output(["jack_lsp"], text=True, timeout=5).splitlines()
        if not any(p.startswith("DAW Lab:Take") for p in ports):
            break
        require(time.monotonic() < deadline, "Temporary Take ports still registered")
        time.sleep(.02)
    require(call("mixer.undo")["transport"]["auto_play"] != auto_play, "Undo lost after failed preflight")
    require(call("mixer.redo")["transport"]["auto_play"] == auto_play, "Redo lost after failed preflight")
    clean = measured("settled", "session.save")
    require(not clean["dirty"] and clean["transport"]["auto_play"] == auto_play, "Lost dirty edit")
    changed_ids = registries() != saved_ids
    current_files = files()
    require(all(current_files.get(name) == data for name, data in media.items()), "Pre-existing audio changed")
    leftovers = current_files.keys() - media.keys()
    print(f"HOST saved IDs changed={changed_ids}, stray files={sorted(leftovers)}, clean/dirty rollback OK", flush=True)

    result = measured("success", "take.start", port, 0)
    require(result["transport"]["recording"] and journal.is_file(), "Cannot record after failures")
    time.sleep(.25)
    result = call("take.finish")
    require(result["transport"]["stopped"] and not result["dirty"] and not journal.exists(), "Retry not committed")
    after = call("session.regions")
    require(len(after) == len(rows) + 1 and all(r in after for r in rows), "Retry changed existing clips")
    host.close()
    verifier = peer(path, "--verify")
    require(sorted(after, key=lambda x: x["id"]) == sorted(verifier.call("session.regions"), key=lambda x: x["id"]),
            "Reopen changed a region")
    require(verifier.call("session.snapshot")["transport"]["auto_play"] == auto_play, "Saved edit missing")
    verifier.close()
    print("HOST retry saved and reopened", flush=True)
    audit(case, count)
    require(not changed_ids and not leftovers, "Failed temporary allocations reached disk")
    print("PASS host repeated failed preflight and clean retry", flush=True)


def run_dummy(work, root, count, expect_retained):
    sys.dont_write_bytecode = True
    sys.path.insert(0, str(HERE.parent / "perf"))
    import strip_audio as lab

    compile_shim(root, HERE.parent / "engine/test_pending_failure.cc", work / "observer.so")
    shutil.copyfile(HERE.parent / "engine/preflight_cleanup.inc.h", work / "preflight_cleanup.inc.h")
    prefix = lab.build(root, work, HERE / "orphan_tracks.cc")
    print("libardour SHA256", lab.digest(work / "libardour.so.3"), flush=True)
    case = work / str(count)
    case.mkdir()
    (case / ".synthetic-orphans").touch()
    (case / "capture-commit-test").touch()
    stages = ("control", "reload") if expect_retained else ("create", "reload", "guards")
    for stage in stages:
        folder = case if stage != "guards" else work / "guards"
        if stage == "guards":
            folder.mkdir()
            (folder / ".synthetic-orphans").touch()
        command = lab.sandbox(work / f"profile-{stage}")
        inside = Path("/studio/lib/ardour9")
        dummy = "backends/libdummy_audiobackend.so"
        command += ["--ro-bind", prefix, "/studio", "--tmpfs", inside / "backends", "--tmpfs", inside / "LV2",
                    "--ro-bind", prefix / "lib/ardour9" / dummy, inside / dummy,
                    "--ro-bind", work / "libardour.so.3", "/engine/libardour.so.3",
                    "--ro-bind", work / "observer.so", "/observer.so", "--setenv", "LD_PRELOAD", "/observer.so",
                    "--ro-bind", work / "native", "/probe", "--bind", folder, "/test", "--chdir", "/test"]
        env = {"LD_LIBRARY_PATH": f"/engine:{inside}", "ARDOUR_DLL_PATH": inside,
               "ARDOUR_BACKEND_PATH": inside / "backends", "ARDOUR_NO_PATCHFILES": "1",
               "ARDOUR_CONFIG_PATH": "/studio/etc/ardour9", "ARDOUR_DATA_PATH": "/studio/share/ardour9",
               "ARDOUR_PANNER_PATH": inside / "panners", "LV2_PATH": inside / "LV2"}
        for key, value in env.items():
            command += ["--setenv", key, value]
        log = work / f"{stage}.log"
        with log.open("w") as stream:
            result = subprocess.run(command + ["--", "/probe", stage, str(count)], timeout=50,
                                    stdout=stream, stderr=subprocess.STDOUT)
        output = log.read_text()
        errors = [line.split("[ERROR]: ")[-1] for line in output.splitlines() if "[ERROR]" in line]
        rename = "could not rename temporary session file /test/Base/Base.tmp to /test/Base/Base.pending (No space left on device)"
        if (result.returncode or output.splitlines().count(f"PASS {stage}") != 1 or "[FATAL]" in output
                or errors != [rename] * (count if stage in ("create", "control") else 0)):
            raise RuntimeError(f"Dummy {stage} exited with {result.returncode}\n{output}")
    if not expect_retained:
        media = list((work / "guards/Base/interchange/Base/audiofiles").glob("Take-*"))
        require(len(media) == 2 and any(p.is_symlink() and os.readlink(p) == "missing" for p in media)
                and any(p.is_file() and p.read_bytes() == b"foreign" for p in media), "Foreign path lost on unload")
        print("PASS stale, retained, renamed, foreign file and dangling symlink guards", flush=True)
    before = observe(case, "baseline")
    require(any(p["name"] == "Keep unused" for p in before["unused"].values()), "Missing unused control")
    retry, _ = take(before, observe(case, "success"))
    loaded = observe(case, "reload")
    track, playlist, source = retry
    require(loaded["tracks"][track]["playlist"] == playlist and loaded["used"][playlist]["regions"] == 1
            and not loaded["sources"][source]["empty"], "Retry did not survive reload")
    audit(case, count, expect_retained)
    print("PASS Dummy control:", "retention reproduced" if expect_retained else "clean removal", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--build-root", type=Path, default=HERE.parents[2])
    parser.add_argument("--keep-under", type=Path)
    parser.add_argument("--takes", type=int, default=12)
    parser.add_argument("--expect-retained", action="store_true", help="require the old removal behavior")
    args = parser.parse_args()
    if not 2 <= args.takes <= 100:
        parser.error("use 2 to 100 failed starts")
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    if args.keep_under:
        work = Path(tempfile.mkdtemp(prefix="orphan-tracks-", dir=args.keep_under.resolve()))
        print("Fixtures", work, flush=True)
        run_dummy(work, args.build_root.resolve(), args.takes, args.expect_retained)
    else:
        with tempfile.TemporaryDirectory(prefix="orphan-tracks-") as tmp:
            run_dummy(Path(tmp).resolve(), args.build_root.resolve(), args.takes, args.expect_retained)


if __name__ == "__main__":
    main()
