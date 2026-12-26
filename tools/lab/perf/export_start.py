# SPDX-License-Identifier: GPL-3.0-or-later
"""Reproduce the session-save / AutoConnect race with the installed Linux utilities.

Run once per condition and exporter, never retry. A deliberate negative control
requires full silence. A silent ordinary render is always an error.
"""
import argparse
import ast
import hashlib
import json
import struct
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
from unittest.mock import patch
import xml.etree.ElementTree as ET

from export_start_routes import missing_master_links, wire_pcm_master

HERE = Path(__file__).resolve().parent
sys.dont_write_bytecode = True
sys.path.insert(0, str(HERE.parent / "experiments"))
import pending_experiment as lab

pcm = lab.stop.test_pcm


def build(work, repo):
    """Compile the schedule probe only, using the installation matching the headers."""
    cache = {}
    for line in (repo / "build/c4che/_cache.py").read_text().splitlines():
        key, _, value = line.partition(" = ")
        if key in ("CXX", "CXXFLAGS", "DEFINES", "PREFIX") or key.startswith("INCLUDES_"):
            cache[key] = ast.literal_eval(value)
    prefix = Path(cache["PREFIX"])
    lib = prefix / "lib/ardour9"
    flags = cache["CXX"] + cache["CXXFLAGS"] + ["-Wno-deprecated-declarations", "-fno-access-control"]
    flags += ["-D" + d for d in cache["DEFINES"]]
    inc = ["session_utils", "libs/ctrl-interface/control_protocol", "libs", "build/libs",
           "libs/ardour", "build/libs/ardour", "build/libs/pbd"]
    for folder in ("libs", "libs/tk"):
        inc.extend(str(p.relative_to(repo)) for p in (repo / folder).iterdir() if p.is_dir())
    for key, value in cache.items():
        if key.startswith("INCLUDES_"):
            inc.extend(value)
    flags += ["-I" + p for p in dict.fromkeys(inc)]
    flags += [HERE / "export_start.cc", "build/session_utils/common.cc.1.o",
              "-L" + str(lib), "-Wl,-rpath-link," + str(lib),
              "-lardour", "-lpbd", "-levoral", "-ltemporal", "-lmidipp"]
    flags += subprocess.check_output(["pkg-config", "--libs", "glibmm-2.4", "giomm-2.4", "libxml-2.0"],
                                     text=True).split()
    subprocess.run(flags + ["-o", work / "schedule"], cwd=repo, check=True, timeout=90)
    return prefix


def controlled_seed(work, prefix, reference):
    """Use the PCM generator unchanged except for its track creation command."""
    normal_run = pcm.run

    def track_step(profile, executable, *args):
        if executable.name != "ardour9-lua":
            return normal_run(profile, executable, *args)
        script, session = args
        if "Session:new_audio_track(2, 2" not in script.read_text():
            raise ValueError("Check native equivalent of updated track.lua")
        (session / ".export-start-synthetic").touch()
        env = lab.isolated_env(profile, prefix)
        with (profile / "log.txt").open("wb") as log:
            subprocess.run([work / "schedule", session], cwd=profile, env=env, check=True,
                           timeout=20, stdout=log, stderr=subprocess.STDOUT)
        if (session / "Blocked.ardour").exists():
            raise ValueError("Timed-out save wrote a snapshot")
        messages = (profile / "log.txt").read_text()
        if ("REJECTED blocked snapshot" not in messages or "SAVED after AutoConnect" not in messages
                or messages.count("[ERROR]") != 1 or "automatic port connections are not ready" not in messages
                or "[FATAL]" in messages):
            raise ValueError(f"Unexpected barrier result: {messages}")
        shutil.copyfile(session / "Base.ardour", work / "before.ardour")

    with patch.object(pcm, "run", track_step):
        return pcm.seed_session(work / "controlled", prefix / "bin", reference)


def check_lua_save(work, prefix, seed):
    """The CLI rebinds save_state only in the standalone Lua interpreter."""
    session = work / "lua" / "Base"
    shutil.copytree(seed, session)
    script = work / "save.lua"
    script.write_text("""
assert(load_session(arg[1], 'Base'))
assert(Session:wait_for_auto_connect(1000))
assert(not Session:wait_for_auto_connect(-1))
local tracks = Session:new_audio_track(2, 2, ARDOUR.RouteGroup(), 8, 'Voice',
    ARDOUR.PresentationInfo.max_order, ARDOUR.TrackMode.Normal, true)
assert(tracks:front())
assert(Session:save_state('Voices') == 0)
assert(Session:wait_for_auto_connect(0))
close_session()
""")
    pcm.run(work / "lua-profile", prefix / "bin/ardour9-lua", script, session)
    root = ET.parse(session / "Voices.ardour")
    voices = [r for r in root.findall("Routes/Route") if r.get("name").startswith("Voice")]
    if len(voices) != 8:
        raise ValueError("Incorrect number of new tracks in Lua snapshot")
    for route in voices:
        outputs = route.findall('IO[@direction="Output"]/Port/Connection')
        if [c.get("other") for c in outputs] != ["Master/audio_in 1", "Master/audio_in 2"]:
            raise ValueError(f"Incomplete Lua track routing: {route.get('name')}")
    print("PASS standalone Lua saved 8 new stereo routes", flush=True)


def sha(data):
    return hashlib.sha256(data).hexdigest()


def render(work, tool, seed, label, xml, kind, reference, *, expect_silence):
    expected = bytes(len(reference)) if expect_silence else reference
    job = work / f"{label}-{tool.name}-{kind}"
    session = job / "Base"
    shutil.copytree(seed, session)
    (session / "Base.ardour").write_bytes(xml)
    wav = job / "output.wav"
    row = {"case": label, "tool": str(tool), "format": kind, "xml_sha256": sha(xml),
           "expected_sha256": sha(expected), "pass": False}
    try:
        log = pcm.run(job / "profile", tool, "-s", str(pcm.RATE), "-b", kind, "-o", wav, session, "Base")
        actual = pcm.payload(wav, kind)
        width = len(expected) // pcm.FRAMES
        frames = struct.Struct(f"{width}s")
        pairs = zip(frames.iter_unpack(actual), frames.iter_unpack(reference))
        changed = sum(a != b for a, b in pairs)
        leading = next((i for i, (frame,) in enumerate(frames.iter_unpack(actual)) if any(frame)), pcm.FRAMES)
        row.update(sha256=sha(actual), silent_leading_frames=leading, different_from_pcm=changed,
                   first_frame=actual[:width].hex(), reference_first=reference[:width].hex())
        if "[ERROR]" in log or "[FATAL]" in log:
            row["error"] = "See exporter log"
        row["pass"] = actual == expected and "error" not in row
    except (OSError, RuntimeError, ValueError, KeyError, struct.error, subprocess.TimeoutExpired) as exc:
        row["error"] = str(exc)
    with (work / "renders.jsonl").open("a") as report:
        report.write(json.dumps(row) + "\n")
    status = "PASS" if row["pass"] else "FAIL"
    print(status, job.name, row.get("sha256"), "silent leading frames", row.get("silent_leading_frames"),
          "different from PCM", row.get("different_from_pcm"), row.get("error", ""), flush=True)
    return row["pass"]


def check(work, repo, stock):
    prefix = build(work, repo)
    tools = (stock / "ardour9-export", prefix / "bin/dawlab9-export")
    for tool in tools:
        print(tool, pcm.run(work / tool.name, tool, "-V").splitlines()[0], flush=True)

    reference = pcm.reference_audio()
    failures = []

    def compare(seed, label, kind, *, expect_silence=False):
        xml = pcm.variant(seed, "1" if kind == "24" else "0.5", False)
        for tool in tools:
            if not render(work, tool, seed, label, xml, kind, reference[kind], expect_silence=expect_silence):
                failures.append(f"{label}-{tool.name}-{kind}")

    # Exact original Lua path. Keep and report even a partially connected seed.
    ordinary = pcm.seed_session(work / "ordinary", prefix / "bin", reference["24"])
    missing = missing_master_links(ET.parse(ordinary / "Base.ardour"))
    print("Ordinary missing endpoints:", len(missing), flush=True)
    if missing:
        failures.append("ordinary snapshot missing stereo endpoints")
    compare(ordinary, "ordinary", "24")
    check_lua_save(work, prefix, ordinary)

    # Same track creation and save calls, scheduled explicitly on either
    # side of the worker. Validate the real late snapshot independently.
    early = controlled_seed(work, prefix, reference["24"])
    late = ET.parse(early / "Connected.ardour")
    if missing_master_links(late):
        raise ValueError("The late snapshot still lacks stereo connections")
    raw = ET.parse(work / "before.ardour")
    if len(missing_master_links(raw)) != 4:
        raise ValueError("The early snapshot did not precede AutoConnect")
    xml = ET.parse(early / "Base.ardour")
    if len(missing_master_links(xml)) != 4:
        raise ValueError("PCM generator changed the early routing, review this control")
    compare(early, "expected-silence", "24", expect_silence=True)

    # The guarded snapshot predates PCM attachment. Keep its saved route
    # graph intact and attach the identical stimulus, gain and range.
    guarded = work / "guarded" / "Base"
    shutil.copytree(early, guarded)
    guarded_xml = ET.parse(guarded / "Base.ardour")
    if late.find(pcm.TRACK).get("audio-playlist") != xml.find(pcm.TRACK).get("audio-playlist"):
        raise ValueError("Snapshots refer to different playlists")
    root = guarded_xml.getroot()
    root[list(root).index(root.find("Routes"))] = late.find("Routes")
    guarded_xml.write(guarded / "Base.ardour", encoding="utf-8", xml_declaration=True)
    compare(guarded, "guarded", "24")

    # Copy before constructing the explicit fixture. Adding the missing
    # four nodes must reproduce the connections saved after AutoConnect.
    wired = work / "explicit" / "Base"
    shutil.copytree(early, wired)
    if wire_pcm_master(xml) != 4 or missing_master_links(xml):
        raise ValueError("Failed to build explicit stereo routing")
    xml.write(wired / "Base.ardour", encoding="utf-8", xml_declaration=True)
    for kind in reference:
        compare(wired, "explicit", kind)
    if failures:
        raise RuntimeError(f"Unexpected result(s) in {work}: {failures}")
    print("PASS ordinary, expected silence, guarded save, explicit stereo PCM24/float/PCM32")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--build-root", type=Path, default=lab.REPO,
                        help="configured source tree matching the installed DAWLab")
    parser.add_argument("--reference-bin", type=Path, default=Path("/usr/bin"))
    parser.add_argument("--keep-under", type=Path, help="retain the full run under this directory")
    args = parser.parse_args()
    if args.keep_under:
        args.keep_under.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="export-start-", dir=args.keep_under)).resolve()
    print("Workspace (always retained on failure):", work, flush=True)
    check(work, args.build_root.resolve(), args.reference_bin.resolve())
    if not args.keep_under:
        shutil.rmtree(work)


if __name__ == "__main__":
    main()
