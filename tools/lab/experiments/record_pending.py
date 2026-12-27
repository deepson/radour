#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Test pending-save failures before recording on a local Linux Waf build.

    python3 tools/lab/experiments/record_pending.py --build-root /path/to/checkout

Needs bwrap, built session_utils and the corresponding Studio prefix. No input
session, audio device, network, Waf build or existing profile is used. Retain the
private directory with --keep-under DIR. The default insists on the protected
start API. --expect-unprotected is a separate negative control for the original
maybe_enable_record(false). That control expects the bug and explicitly cancels
the unsafe arm before rolling. It cannot certify the protected start path.
"""
import argparse
import math
from pathlib import Path
import resource
import shutil
import struct
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET

HERE = Path(__file__).resolve().parent
sys.dont_write_bytecode = True
sys.path.insert(0, str(HERE.parent / "perf"))
import record_guard as guard
import strip_audio as lab

ERRORS = {
    "open": ("state could not be saved to /job/Base/Base.tmp",
             'Could not remove temporary session file at path "/job/Base/Base.tmp" (Directory not empty)'),
    "rename": ("could not rename temporary session file /job/Base/Base.tmp to /job/Base/Base.pending (Is a directory)",),
}


def run(work, prefix, case, mode, stage):
    profile = work / f"{case.name}-{stage}-profile"
    command = lab.sandbox(profile)
    inside = Path("/studio/lib/ardour9")
    dummy = "backends/libdummy_audiobackend.so"
    command += ["--ro-bind", prefix, "/studio", "--tmpfs", inside / "backends", "--tmpfs", inside / "LV2",
                "--ro-bind", prefix / "lib/ardour9" / dummy, inside / dummy,
                "--ro-bind", work / "libardour.so.3", "/engine/libardour.so.3",
                "--ro-bind", work / "native", "/probe", "--bind", case, "/job", "--chdir", "/job"]
    env = {"LD_LIBRARY_PATH": f"/engine:{inside}", "ARDOUR_DLL_PATH": inside,
           "ARDOUR_BACKEND_PATH": inside / "backends", "ARDOUR_NO_PATCHFILES": "1",
           "ARDOUR_CONFIG_PATH": "/studio/etc/ardour9", "ARDOUR_DATA_PATH": "/studio/share/ardour9",
           "ARDOUR_PANNER_PATH": inside / "panners", "LV2_PATH": inside / "LV2"}
    for key, value in env.items():
        command += ["--setenv", key, value]
    log = profile / "log.txt"
    with log.open("w") as stream:
        result = subprocess.run(command + ["--", "/probe", mode, stage], timeout=35,
                                stdout=stream, stderr=subprocess.STDOUT)
    output = log.read_text()
    lines = output.splitlines()
    errors = tuple(line.split("[ERROR]: ")[-1] for line in lines if "[ERROR]" in line)
    if (result.returncode or lines.count(f"PASS {stage}") != 1 or "[FATAL]" in output
            or errors != ERRORS.get(stage, ()) or output.count("[ERROR]") != len(errors)):
        raise RuntimeError(f"{case.name} {stage} exited with {result.returncode}\n{output}")
    for line in lines:
        if line.startswith(("FAULT ", "CAPTURE ")):
            print(line, flush=True)
    if stage != "reopen":
        capture, = (line.split()[1:] for line in lines if line.startswith("CAPTURE "))
        return capture


def inspect(case, xml, takes):
    """Match live clips and stereo sources to the active playlist and both physical PCM files."""
    root = ET.parse(case / xml).getroot()
    route = guard.one(root, "Routes/Route[@name='Voice']")
    playlist = guard.one(root, "Playlists/Playlist")
    guard.require(root.get("sample-rate") == "48000" and route.get("audio-playlist") == playlist.get("id")
                  and len(playlist.findall("Region")) == len(takes), f"Wrong active playlist in {xml}")
    if xml == "armed.xml":
        guard.require(guard.one(route, "Controllable[@name='rec-enable']").get("value") == "1",
                      "Saved pending does not preserve the armed track")
    data = {}
    for start, offset, frames, clip, left, right in takes:
        start, offset, frames = map(int, (start, offset, frames))
        region = guard.one(playlist, f"Region[@id='{clip}']")
        guard.require(region.get("length") == f"{guard.stamp(frames - offset)}@{guard.stamp(start)}"
                      and region.get("start") == guard.stamp(offset) and guard.sources(region) == (left, right),
                      f"Wrong region in {xml}")
        for side, sid, period in (("L", left, 48), ("R", right, 24)):
            source = guard.one(root, f"Sources/Source[@id='{sid}']")
            name = source.attrib["name"]
            guard.require(name == Path(name).name and name.endswith(f"%{side}.wav") and name not in data
                          and source.get("natural-position") == guard.stamp(start - offset), f"Bad source {name}")
            blob = (case / "Base/interchange/Base/audiofiles" / name).read_bytes()
            pcm = guard.wave_data(blob, frames)
            samples = struct.unpack_from(f"<{period}f", pcm)
            peak = samples.index(max(samples))
            guard.require(all(abs(v - .12589 * math.cos(math.tau * (i - peak) / period)) < 2e-6
                              for i, v in enumerate(samples)) and pcm[period * 4:] == pcm[:-period * 4],
                          f"Wrong Dummy signal in {name}")
            data[name] = blob
    return data


def suite(work, root, legacy):
    source = HERE / "record_pending.cc"
    if legacy:
        original, source = source, work / "legacy.cc"
        source.write_text("#define RECORD_PENDING_LEGACY\n" + original.read_text())
    prefix = lab.build(root, work, source)
    print("libardour SHA256", lab.digest(work / "libardour.so.3"), flush=True)
    seed = work / "seed"
    seed.mkdir()
    (seed / ".record-pending-synthetic").touch()
    first = run(work, prefix, seed, "plain", "seed")
    original = inspect(seed, "Base/Base.ardour", [first])
    modes = ("plain",) if legacy else ("plain", "count", "preroll")
    faults = ("open", "rename") if legacy else ("open", "rename", "suspended")
    for mode in modes:
        for fault in faults:
            case = work / f"{mode}-{fault}"
            shutil.copytree(seed, case)
            second = run(work, prefix, case, mode, fault)
            guard.require(inspect(case, "armed.xml", [first]) == original, "Retry lost the previous recording")
            audio = inspect(case, "Base/Retry.ardour", [first, second])
            run(work, prefix, case, mode, "reopen")
            for path in ("Base/Base.ardour", "Base/Base.ardour.bak", "Base/Base.history"):
                guard.require((seed / path).read_bytes() == (case / path).read_bytes(), f"Overwritten {path}")
            guard.require(inspect(case, "Base/Base.ardour", [first]) == original, "Previous audio modified")
            guard.require(inspect(case, "Base/Retry.ardour", [first, second]) == audio, "Audio changed on reload")
            guard.require(sorted(p.name for p in (case / "Base").rglob("*.wav")) == sorted(audio), "Stray audio file")
            for ext in ("tmp", "pending", "reclog"):
                guard.require(not list((case / "Base").glob(f"*.{ext}")), f"Leftover {ext} after saving retry")
    label = "legacy bug reproduced, manual cancellation" if legacy else "protected starts, immediate retry"
    print(f"PASS {label}: {len(modes) * len(faults)} cases with stereo reload")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--build-root", type=Path, default=HERE.parents[2])
    parser.add_argument("--keep-under", type=Path)
    parser.add_argument("--expect-unprotected", action="store_true", help="Require the legacy Enabled regression")
    args = parser.parse_args()
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    if args.keep_under:
        work = Path(tempfile.mkdtemp(prefix="record-pending-", dir=args.keep_under.resolve()))
        print("Fixtures", work, flush=True)
        suite(work, args.build_root.resolve(), args.expect_unprotected)
    else:
        with tempfile.TemporaryDirectory(prefix="record-pending-") as tmp:
            suite(Path(tmp).resolve(), args.build_root.resolve(), args.expect_unprotected)


if __name__ == "__main__":
    main()
