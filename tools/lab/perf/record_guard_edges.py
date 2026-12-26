#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Measure the first safe capture boundary and a queued next take on Dummy."""

import argparse
import hashlib
import math
from pathlib import Path
import resource
import shutil
import struct
import tempfile
import xml.etree.ElementTree as ET

import record_guard as guard
from record_guard import require

BLOCKS = (64, 128, 256, 512, 1024)
CUE = 3821
START, END = guard.PUNCHES[0]
BAD_LOCATE = "bad transition, current state = DeclickToStop/WaitingForButler/Forwards event = Locate"


def boundary(block, mode):
    """Exclusive transport bound. Round from the actual locate, not session zero."""
    cue = {"aligned": 3805, "plus-one": 3804, "last-frame": 3804}.get(mode, CUE)
    latency = 73 + 3 * block // 4 + 16

    def ceil_cycle(frame):
        return cue + ((frame - cue + block - 1) // block) * block

    out = ceil_cycle(END)
    full = ceil_cycle(END + latency)
    stop = {"short-stop": out, "one-before": full - block, "last-frame": full - block}.get(mode, full)
    frames = min(END - START, stop - latency - START)
    return stop, frames, (full - out) // block


def samples(raw, expected, label):
    require(len(raw) == len(expected), f"{label} reference size")
    if raw != expected:
        first = next(i for i, (a, b) in enumerate(zip(raw, expected)) if a != b) // 4
        raise ValueError(f"{label} PCM mismatch at frame {first}")
    values = [v for v, in struct.iter_unpack("<f", raw)]
    require(all(math.isfinite(v) for v in values) and min(values) < -.5 and max(values) > .5,
            f"{label} missing sweep")
    require(raw[:-192] != raw[192:], f"{label} ambiguous 48-frame shift")


def verify_files(case, rows, frames, hashes):
    audio = case / "Base/interchange/Base/audiofiles"
    require({p.name for p in audio.iterdir()} == {r[-1] for r in rows}, "unexpected or missing files")
    identities = []
    for i, row in enumerate(rows):
        take, channel = i // 2 + 1, i % 2
        path = audio / row[-1]
        require(path.is_file() and not path.is_symlink(), f"bad path {path}")
        stat = path.stat()
        identities.append((stat.st_dev, stat.st_ino))
        ref = (case / f"input-{take}-{channel}.f32").read_bytes()
        blob = path.read_bytes()
        samples(guard.wave_data(blob, frames), ref, path)
        require(hashlib.sha256(blob).hexdigest() == hashes[i], f"changed file {path}")
    require(len(set(identities)) == len(rows), "aliased WAVs")
    return identities


def check_case(work, prefix, mode, block):
    case = work / f"{mode}-{block}"
    case.mkdir()
    (case / ".record-guard-synthetic").touch()
    (case / f".{mode}").touch()
    print(f"CASE {case.name}", flush=True)
    lines = guard.run_stage(work, prefix, case, block, 0,
                            expected_errors=(BAD_LOCATE,) if mode == "direct" else ())
    if mode in ("order-control", "stale-control"):
        expected = ("CONTROL missing-start" if mode == "stale-control"
                    else f"CONTROL deferred-EndRoll cancelled-StartRoll {CUE}")
        require(expected in lines and not list(case.rglob("*.wav")), expected)
        print(f"OBSERVED {case.name} {expected}", flush=True)
        return
    if mode == "direct":
        require(any(line.startswith("CONTROL rejected-Locate ") for line in lines), "no rejected locate")

    if mode in ("on-pass", "on-history"):
        require(lines.count("OVERLAP 3") == 1, "expected simultaneous PostTransportStop and Locate")

    count = 2 if mode in ("safe", "barrier", "aligned", "plus-one", "on-pass", "on-history") else 1
    stop, frames, cycles = boundary(block, mode)
    clips, hashes = [], []
    for take in range(1, count + 1):
        edge, = [line.split()[2:] for line in lines if line.startswith(f"EDGE {take} ")]
        fields = {k: int(v) for k, v in zip(edge[::2], edge[1::2], strict=True)}
        require(fields["stop"] == stop and fields["frames"] == fields["copied"] == frames
                and fields["writer"] == START + frames, f"{case.name} unexpected edge {fields}")
        signals = 0 if take == 1 and mode == "on-history" else 1
        require(fields["pass"] == fields["save"] == (fields["passwork"] & 1) == signals,
                f"{case.name} notifications {fields}")
        full_cycle = fields["out"] + cycles if frames == END - START else 0
        require(fields["full"] == full_cycle and fields["out"] < fields["stopped"] <= fields["ready"]
                and not (fields["work"] & 1) and fields["startup"] >= 0, f"{case.name} cycle order {fields}")
        clip, = [line.split()[2:] for line in lines if line.startswith(f"CLIP {take} ")]
        clips.append(tuple(clip))
        for channel in (0, 1):
            sha, = [line.split()[3] for line in lines if line.startswith(f"WAV {take} {channel} ")]
            hashes.append(sha)

    def state(path):
        return guard.manifest(ET.parse(path).getroot(), clips, captured_frames=frames)

    rows = state(case / "pair.xml")
    require(state(case / "Base/Base.ardour") == rows, "saved state mismatch")
    ids = verify_files(case, rows, frames, hashes)
    if count == 2:
        reopened = guard.run_stage(work, prefix, case, block, 1)
        require("HISTORY 2" in reopened and state(case / "reopened.xml") == rows
                and state(case / "Base/Base.ardour") == rows, "replay/restore mismatch")
        require(verify_files(case, rows, frames, hashes) == ids, "replaced WAVs")
        label = "OBSERVED missing pass/save" if mode == "on-history" else "VERIFIED"
        print(f"{label} {case.name} stop={stop} frames={frames} takes=2 restored=2", flush=True)
    else:
        print(f"OBSERVED {case.name} stop={stop} frames={frames} missing={END - START - frames}", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--build-root", type=Path, default=guard.HERE.parents[2])
    parser.add_argument("--keep-under", type=Path, help="retain the unique scratch directory here")
    parser.add_argument("--controls", action="store_true",
                        help="also characterize known failures, requiring their exact symptoms")
    args = parser.parse_args()
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    work = Path(tempfile.mkdtemp(prefix="record-edges-", dir=args.keep_under)).resolve()
    print(f"Scratch {work}", flush=True)
    prefix = guard.build(args.build_root.resolve(), work, edges=True)
    print("libardour SHA256", hashlib.sha256((work / "libardour.so.3").read_bytes()).hexdigest(), flush=True)
    for block in BLOCKS:
        check_case(work, prefix, "safe", block)
        check_case(work, prefix, "on-pass", block)
    check_case(work, prefix, "barrier", 512)
    check_case(work, prefix, "aligned", 256)
    check_case(work, prefix, "plus-one", 256)
    print("PASS guarded 26 takes, 52 WAV files, 13 history reloads", flush=True)
    if args.controls:
        for mode in ("order-control", "stale-control", "direct"):
            check_case(work, prefix, mode, 512)
        for block in BLOCKS:
            check_case(work, prefix, "on-history", block)
            check_case(work, prefix, "short-stop", block)
            if boundary(block, "safe")[2] > 1:
                check_case(work, prefix, "one-before", block)
        check_case(work, prefix, "last-frame", 256)
        print("OBSERVED known failures in 16 isolated controls", flush=True)
    if not args.keep_under:
        shutil.rmtree(work)


if __name__ == "__main__":
    main()
