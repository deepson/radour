#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Time Playback.render on two synthetic long-GOP movies and verify the displayed frame.

Run python3 tools/lab/monitor/seek_latency.py --csv seeks.csv
Use --size 3840x2160 for a slower 4K run. Requires the test_monitor.py prerequisites
and ffprobe. The clock excludes GTK polling, painting, fixture generation and checks.
The first request includes opening the decoder, with data already in the OS cache.
"""

import argparse
from bisect import bisect_right
from contextlib import nullcontext
import csv
from fractions import Fraction
import json
import math
import os
from pathlib import Path
import random
import shlex
import statistics
import subprocess
import sys
import tempfile

sys.dont_write_bytecode = True
from test_monitor import HERE, PACKAGES, ROOT

GOP = 240
COUNT = 3 * GOP
FIELDS = ("file", "size", "seed", "time_base", "start_pts", "trial", "phase", "request_us",
          "expected_pts", "actual_pts", "expected_id", "pixel_id", "frames_from_key",
          "redraw", "render_ns", "ok")


def build(binary):
    target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "rust-daw/target"))
    archive = target.resolve() / "release/libdaw_cues.a"
    if not archive.is_file():
        raise SystemExit(f"Build daw-cues in release mode first. Missing {archive}")
    flags = subprocess.check_output(["pkg-config", "--cflags", "--libs", *PACKAGES], text=True)
    subprocess.run([*shlex.split(os.environ.get("CXX", "c++")), "-std=c++17", "-O2",
                    "-Wall", "-Wextra", "-I", ROOT / "gtk2_ardour", HERE / "seek_latency.cc",
                    archive, *shlex.split(flags), "-pthread", "-ldl", "-o", binary], check=True)


def generate(path, size, variable):
    # Stamp the frame number before changing timestamps. Black/white cell centres
    # survive H.264, YUV420 and downscaling. Only compressed movies go to disk.
    filters = ["drawbox=x=0:y=0:w=iw:h=ih/8:color=black:t=fill"]
    for cell in (0, *range(2, 14), 15):
        box = f"drawbox=x=iw*{cell}/16:y=0:w=iw/16:h=ih/8:color=white:t=fill"
        if 2 <= cell < 14:
            box += f":enable='mod(floor(n/{1 << (cell - 2)}),2)'"
        filters.append(box)
    if variable:
        # Alternate one- and two-tick intervals and hold one frame for over 2 s.
        filters.append(f"setpts='N+floor(N/3)+60*gte(N,{COUNT // 2})'")
    subprocess.run(["ffmpeg", "-v", "error", "-nostdin", "-filter_threads", "1",
                    "-f", "lavfi", "-i", f"testsrc2=size={size}:rate=30000/1001",
                    "-frames:v", str(COUNT), "-vf", ",".join(filters),
                    "-fps_mode", "vfr" if variable else "passthrough",
                    "-c:v", "libx264", "-threads", "1", "-preset", "veryfast",
                    "-pix_fmt", "yuv420p", "-crf", "18", "-g", str(GOP), "-bf", "3",
                    "-x264-params", "scenecut=0:b-adapt=0:open-gop=0",
                    "-output_ts_offset", "3" if variable else "0", path],
                   check=True, timeout=600)


def reference(path, variable):
    # A single sequential decode. No seeks, nominal frame rate or rounded *_time.
    data = json.loads(subprocess.check_output([
        "ffprobe", "-v", "error", "-protocol_whitelist", "file", "-threads", "1",
        "-select_streams", "v:0", "-show_frames", "-show_streams", "-show_entries",
        "stream=time_base,start_pts:frame=best_effort_timestamp,key_frame,pict_type",
        "-of", "json", path], timeout=300))
    stream, = data["streams"]
    base = Fraction(stream["time_base"])
    origin = int(stream.get("start_pts", 0))
    frames = data["frames"]
    pts = [int(f["best_effort_timestamp"]) for f in frames]
    keys = [i for i, f in enumerate(frames) if int(f["key_frame"])]
    if (len(pts) != COUNT or keys != list(range(0, COUNT, GOP))
            or not any(f["pict_type"] == "B" for f in frames)):
        raise ValueError(f"{path.name} unexpected GOP structure, count {len(pts)}, keys {keys}")
    # First whole microsecond at which the frame is eligible for display.
    starts = [math.ceil((p - origin) * base * 1_000_000) for p in pts]
    steps = [b - a for a, b in zip(starts, starts[1:])]
    if (starts[0] != 0 or min(steps) <= 0 or origin * base != (3 if variable else 0)
            or (variable and steps[COUNT // 2 - 1] <= 2_000_000)
            or (not variable and max(steps) - min(steps) > 1)):
        raise ValueError(f"{path.name} unexpected timeline {origin=} {min(steps)=} {max(steps)=}")
    return base, origin, pts, starts, keys


def schedule(starts, keys, variable, seed, count):
    yield "open", 0
    yield "repeat", 0
    for delta in (-1000, 1000):
        yield "anchor", 0
        yield ("below_gap" if delta < 0 else "above_gap"), 1_500_000 + delta
    for key in keys[1:]:
        for delta in (-1, 0, 1):
            # Force an actual seek from either side for each boundary check.
            yield "anchor", starts[key - GOP]
            yield "key_forward", starts[key] + delta
            yield "anchor", starts[key + 60]
            yield "key_reverse", starts[key] + delta
        yield "anchor", starts[key - 1]
        for index in range(key - 2, key - 6, -1):
            yield "step_reverse", starts[index]
        for index in range(key - 4, key):
            yield "step_forward", starts[index]
    if variable:
        end = starts[COUNT // 2]
        yield "anchor", starts[COUNT // 2 - 1]
        yield "held_frame", end - 1
        yield "leave_hold", end
        yield "repeat", end + 1
    yield "past_end", starts[-1] + 1_000_000
    yield "before_start", -1
    yield "repeat", 0
    yield "repeat", starts[1] - 1
    yield "first_step", starts[1]
    yield "rewind", 0
    rng = random.Random(seed)
    for i in range(count):
        # Disjoint thirds guarantee a real jump even when two draws are close.
        lo, hi = (0, starts[GOP]) if i % 2 else (starts[-GOP], starts[-1] + 1)
        yield "random", rng.randrange(lo, hi)


def summarize(samples):
    for phase, values in samples.items():
        values.sort()
        n = len(values)
        line = f"  {phase:14} n={n:4} median={statistics.median(values):8.3f}"
        if n >= 20:
            line += f" p95={values[math.ceil(.95 * n) - 1]:8.3f}"
        if n >= 100:
            line += f" p99={values[math.ceil(.99 * n) - 1]:8.3f}"
        print(f"{line} max={values[-1]:8.3f} ms")


def check(binary, path, variable, args, writer):
    base, origin, pts, starts, keys = reference(path, variable)
    requests = list(schedule(starts, keys, variable, args.seed, args.random_seeks))
    print(f"{path.name} {args.size} -> 640x360, {base=}, {origin=}, {keys=}", flush=True)
    output = subprocess.check_output([binary, path], text=True, timeout=args.timeout,
                                     input="".join(f"{us}\n" for _, us in requests))
    lines = output.splitlines()
    if len(lines) != len(requests):
        raise RuntimeError(f"Expected {len(requests)} results, got {len(lines)}")
    samples = {}
    errors = 0
    for i, ((phase, us), line) in enumerate(zip(requests, lines)):
        echoed, actual, pixel, redraw, ns = map(int, line.split())
        index = max(0, bisect_right(starts, us) - 1)
        key = keys[bisect_right(keys, index) - 1]
        ok = (echoed == us and actual == pts[index] and pixel == index
              and (phase not in ("repeat", "held_frame") or not redraw))
        if writer:
            writer.writerow((path.name, args.size, args.seed, base, origin, i, phase, us,
                             pts[index], actual, index, pixel, index - key, redraw, ns, int(ok)))
        if not ok:
            errors += 1
            print(f"FAIL {path.name} #{i} {phase} {us} us expected PTS/ID {pts[index]}/{index}"
                  f" got {actual}/{pixel} {redraw=} {echoed=}", file=sys.stderr)
        elif phase != "anchor":
            samples.setdefault(phase, []).append(ns / 1e6)
    summarize(samples)
    print(f"Checked {len(lines)} requests including anchors, {errors} failures", flush=True)
    return errors


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--size", choices=("640x360", "1920x1080", "3840x2160"), default="640x360")
    parser.add_argument("--random-seeks", type=int, default=32, help="Additional jumps per movie")
    parser.add_argument("--seed", type=int, default=42)
    parser.add_argument("--csv", type=Path, help="New CSV for all observations, including failures")
    parser.add_argument("--timeout", type=int, default=1200, help="Seconds per decoder run")
    args = parser.parse_args()
    if args.random_seeks < 0 or args.timeout < 1:
        parser.error("Use a nonnegative seek count and a positive timeout")
    with tempfile.TemporaryDirectory(prefix="lab-seeks-") as tmp:
        binary = Path(tmp).resolve() / "seek_latency"
        build(binary)
        output = args.csv.open("x", newline="", encoding="utf-8") if args.csv else nullcontext()
        with output as sink:
            writer = csv.writer(sink, lineterminator="\n") if sink else None
            if writer:
                writer.writerow(FIELDS)
            errors = 0
            for variable, name in ((False, "fixed.mp4"), (True, "variable.mkv")):
                path = binary.parent / name
                print(f"Generating {name} {args.size}, seed {args.seed}", flush=True)
                generate(path, args.size, variable)
                errors += check(binary, path, variable, args, writer)
    if errors:
        raise SystemExit(f"Incorrect seeks: {errors}")


if __name__ == "__main__":
    main()
