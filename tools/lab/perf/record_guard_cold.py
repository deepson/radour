#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Strict Dummy capture after deferred seek. Every case must produce two exact takes."""

import argparse
import hashlib
from pathlib import Path
import resource
import shutil
import tempfile
import xml.etree.ElementTree as ET

import record_guard as guard
from record_guard import require
from record_guard_edges import CUE, END, START, verify_files

FRAMES = END - START
CHANGES = {"fixed": 0, "near": 0, "before": 17, "after": 16, "shrink": -16, "edge": -9, "running": 16}
SEEK = [(mode, block) for block in (256, 64, 512) for mode in ("fixed", "before", "near")] + [("running", 256)]
LATE = [(mode, block) for block in (256, 64, 512) for mode in ("after", "shrink")] + [("edge", 64)]


def timing(block, mode):
    cue = START - 1 if mode == "near" else CUE
    capture = 73 + 3 * block // 4 + 16
    playback = 31 + block // 4 + 16 + 37
    final = capture if mode == "running" else capture + CHANGES[mode]
    published = {"before": cue, "after": cue + block, "shrink": cue + block,
                 "edge": START + 128, "running": START + 4096}.get(mode, -1)
    stop = cue + ((END + final - cue + block - 1) // block) * block

    def bounds(offset):
        return f"{START + offset + playback} {END + offset + playback}"

    resumed = final if mode == "before" else capture
    expected = (f"prepared {bounds(capture)} resumed {bounds(resumed)} actual {bounds(final)} "
                f"offsets {final} {playback} change {published} writing {int(mode == 'running')} "
                f"starts 1 origin {START}")
    return cue, stop, expected


def shift(raw, ref):
    """Signed source displacement of WAV[0], in frames. Diagnostic only."""
    if len(raw) != len(ref) or len(raw) < 256:
        return None
    if raw == ref:
        return 0
    for n in (1, 9, 16, 17):
        if raw[4 * n:] == ref[:-4 * n]:
            return -n
        if raw[:-4 * n] == ref[4 * n:]:
            return n
    return None


def media(case, rows, hashes):
    try:
        return verify_files(case, rows, FRAMES, hashes)
    except ValueError:
        # Even a correct-looking region with the right length can be shifted.
        # Report both channels, then preserve the original failure.
        for i, row in enumerate(rows):
            path = case / "Base/interchange/Base/audiofiles" / row[-1]
            if path.is_symlink() or not path.is_file():
                continue
            try:
                raw = guard.wave_data(path.read_bytes(), FRAMES)
                ref = (case / f"input-{i//2 + 1}-{i%2}.f32").read_bytes()
                print(f"DISPLACEMENT {path.name} {shift(raw, ref)}", flush=True)
            except (OSError, ValueError, KeyError):
                continue
        raise


def check_case(work, prefix, mode, block):
    case = work / f"{mode}-{block}"
    case.mkdir()
    (case / ".record-guard-synthetic").touch()
    (case / f".{mode}").touch()
    print(f"CASE {case.name}", flush=True)
    lines = guard.run_stage(work, prefix, case, block, 0)
    cue, stop, expected = timing(block, mode)
    clips, hashes = [], []
    for take in (1, 2):
        pairs, = [line.split()[2:] for line in lines if line.startswith(f"EDGE {take} ")]
        edge = {k: int(v) for k, v in zip(pairs[::2], pairs[1::2], strict=True)}
        # A change made during writing applies to the *next* take.
        expected_stop = timing(block, "after")[1] if mode == "running" and take == 2 else stop
        require(edge["stop"] == expected_stop and edge["copied"] == edge["frames"] == FRAMES
                and edge["writer"] == END and edge["pass"] == edge["save"] == 1
                and edge["out"] <= edge["full"] < edge["stopped"] <= edge["ready"], f"bad edge {edge}")
        clip, = [line.split()[2:] for line in lines if line.startswith(f"CLIP {take} ")]
        clips.append(tuple(clip))
        for channel in (0, 1):
            sha, = [line.split()[3] for line in lines if line.startswith(f"WAV {take} {channel} ")]
            hashes.append(sha)

    def state(path):
        return guard.manifest(ET.parse(path).getroot(), clips)

    rows = state(case / "pair.xml")
    require(state(case / "Base/Base.ardour") == rows, "saved state mismatch")
    ids = media(case, rows, hashes)
    cold, = [line for line in lines if line.startswith("COLD ")]
    startup = int(cold.split()[5])
    require(cold == f"COLD {block} cue {cue} startup {startup} {expected}", f"bad preparation {cold}")
    require(startup >= 0 and (block != 64 or startup > 0), "missed cold engine window")
    reopened = guard.run_stage(work, prefix, case, block, 1)
    require("HISTORY 2" in reopened and state(case / "reopened.xml") == rows
            and state(case / "Base/Base.ardour") == rows, "reload or history mismatch")
    require(media(case, rows, hashes) == ids, "media replaced on reload")
    print(f"VERIFIED {case.name} cue={cue} stop={stop} frames={FRAMES} takes=2", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--build-root", type=Path, default=guard.HERE.parents[2])
    parser.add_argument("--libardour", type=Path, help="copy an ABI-matched local candidate into the sandbox")
    parser.add_argument("--keep-under", type=Path, help="retain the unique scratch directory here")
    parser.add_argument("--suite", choices=["all", "seek", "late"], default="all",
                        help="seek covers cold start and latency before seek, late changes latency after seek")
    args = parser.parse_args()
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    work = Path(tempfile.mkdtemp(prefix="record-cold-", dir=args.keep_under)).resolve()
    print(f"Scratch {work}", flush=True)
    prefix = guard.build(args.build_root.resolve(), work, cold=True)
    lib = work / "libardour.so.3"
    if args.libardour:
        shutil.copyfile(args.libardour.resolve(strict=True), lib)
    print("libardour SHA256", hashlib.sha256(lib.read_bytes()).hexdigest(), flush=True)
    cases = {"seek": SEEK, "late": LATE, "all": SEEK + LATE}[args.suite]
    failures = []
    for mode, block in cases:
        try:
            check_case(work, prefix, mode, block)
        except ValueError as exc:
            # Keep all independent PCM comparisons. Never retry a failed take.
            failures.append(f"{mode}-{block}")
            print(f"FAILED {mode}-{block} {exc}", flush=True)
    require(not failures, f"cold regression failed in {', '.join(failures)}")
    count = len(cases)
    print(f"PASS cold {args.suite} {count*2} takes, {count*4} WAV files, {count} history reloads", flush=True)
    if not args.keep_under:
        shutil.rmtree(work)


if __name__ == "__main__":
    main()
