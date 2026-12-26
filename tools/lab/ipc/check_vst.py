#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Build a standalone two-process VST3 event/automation IPC test on Linux."""

import argparse
import csv
import io
import os
from pathlib import Path
import resource
import subprocess
import sys
import tempfile


def validate(data, blocks):
    expected = {(path, frames, notes, points)
                for path in ("direct", "staged") for frames in (32, 64, 128, 256, 1024)
                for notes, points in ((0, 0), (8, 32), (64, 256))}
    sizes = set()
    for row in csv.DictReader(io.StringIO(data)):
        path = row.pop("path")
        f = {key: int(value) for key, value in row.items()}
        n, notes, points = f["frames"], f["notes"], f["points"]
        expected.remove((path, n, notes, points))
        sizes.add(f["bus_bytes"])
        staged = path == "staged"
        if not (f["blocks"] == blocks
                and f["bulk_bytes"] == staged * 2 * (8 * n + 16 * notes + 10 * points)
                and f["bulk_copies"] == staged * 2 * (2 + bool(notes) + 2 * (points // 32))
                and 0 < f["client_p50_ns"] <= f["roundtrip_p50_ns"]):
            raise ValueError(f"Bad profile: {path} {f}")
    if expected or len(sizes) != 1 or not 0 < sizes.pop() <= 300 * 1024:
        raise ValueError(f"Missing profiles or inconsistent memory budget: {expected}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--blocks", type=int, default=8, help="timed blocks per profile after eight warmups")
    parser.add_argument("--ubsan", action="store_true", help="undefined behavior checks, ignore timings")
    args = parser.parse_args()
    if not 1 <= args.blocks <= 1_000_000:
        parser.error("--blocks must be in [1, 1000000]")
    src = Path(__file__).resolve().parent
    flags = [os.environ.get("CXX", "c++"), "-std=c++17", "-Wall", "-Wextra", "-Werror",
             "-O2", "-ffp-contract=off", "-isystem", src.parents[2] / "libs" / "vst3"]
    if args.ubsan:
        flags += ["-fsanitize=undefined", "-fno-sanitize-recover=all"]
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    with tempfile.TemporaryDirectory(prefix="lab-vst-ipc-") as work:
        env = dict(PATH=os.environ.get("PATH", os.defpath), HOME=work, TMPDIR=work, LC_ALL="C")

        def command(argv):
            return subprocess.check_output(argv, cwd=work, env=env, text=True, timeout=30 + args.blocks // 100)

        objects = []
        for name in ("ring", "vst_ipc", "vst_probe"):
            obj = name + ".o"
            command([*flags, "-c", src / (name + ".cc"), "-o", obj])
            objects.append(obj)
            if not args.ubsan and name != "vst_probe":
                imports = {line.split()[-1] for line in command(["nm", "-u", obj]).splitlines() if line.strip()}
                if imports - {"memcpy", "memmove", "memset"}:
                    raise RuntimeError(f"Review imports of {obj}: {sorted(imports)}")
                print(obj, "imports", sorted(imports), file=sys.stderr)
        command([*flags, *objects, "-Wl,-z,now", "-o", "vst-probe"])
        report = command(["./vst-probe", str(args.blocks)])
        validate(report, args.blocks)
        sys.stdout.write(report)


if __name__ == "__main__":
    main()
