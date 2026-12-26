#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Build a standalone Linux IPC probe. Only CSV goes to stdout."""
import argparse
import csv
import io
import os
from pathlib import Path
import subprocess
import sys
import tempfile


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--blocks", type=int, default=16, help="timed iterations per profile after eight warmups")
    parser.add_argument("--sanitize", action="store_true", help="ASan/UBSan, no performance conclusions")
    args = parser.parse_args()
    if not 1 <= args.blocks <= 1_000_000:
        parser.error("--blocks must be 1..1000000")
    src = Path(__file__).resolve().parent
    with tempfile.TemporaryDirectory(prefix="lab-ipc-") as tmp:
        work = Path(tmp)
        env = dict(PATH=os.environ["PATH"], HOME=tmp, TMPDIR=tmp, LC_ALL="C", ASAN_OPTIONS="detect_leaks=0")
        flags = [os.environ.get("CXX", "c++"), "-std=c++17", "-Wall", "-Wextra", "-Werror",
                 "-O2", "-fno-exceptions", "-fno-rtti"]
        if args.sanitize:
            flags += ["-O1", "-fsanitize=address,undefined", "-fno-sanitize-recover=all", "-fno-omit-frame-pointer"]
        subprocess.run(flags + ["-c", src / "ring.cc", "-o", "ring.o"], env=env, cwd=work, check=True)
        if not args.sanitize:
            # Keep allocation, OS calls, libatomic locks and logging out
            # of the production object. The DSP callback is caller-owned.
            nm = subprocess.check_output(["nm", "-u", "ring.o"], env=env, cwd=work, text=True)
            imports = {line.split()[-1] for line in nm.splitlines() if line.strip()}
            unexpected = imports - {"memcpy", "memset", "memmove"}
            if unexpected:
                raise RuntimeError(f"review unexpected imports of ring.o: {sorted(unexpected)}")
            print("ring.o imports", sorted(imports), file=sys.stderr)
        subprocess.run(flags + [src / "probe.cc", "ring.o", "-o", "probe"], env=env, cwd=work, check=True)
        data = subprocess.check_output([work / "probe", str(args.blocks)], cwd=work, env=env, text=True,
                                       timeout=20 + args.blocks // 1000)
        rows = list(csv.DictReader(io.StringIO(data)))
        expected = {(c, n, p) for c in (1, 2, 6) for n in (64, 128, 256, 1024)
                    for p in ("copy", "copy_invert", "ipc_client", "ipc_roundtrip")}
        for row in rows:
            expected.remove((int(row["channels"]), int(row["frames"]), row["path"]))
            if int(row["blocks"]) != args.blocks or not 0 <= int(row["p50_ns"]) <= int(row["p95_ns"]) <= int(row["p99_ns"]):
                raise ValueError(f"invalid profile: {row}")
        if expected:
            raise ValueError(f"missing profiles: {expected}")
        sys.stdout.write(data)


if __name__ == "__main__":
    main()
