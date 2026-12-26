#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Check two native VST3 processors sharing planar audio and sidechain slots."""

import argparse
import csv
import io
import os
from pathlib import Path
import resource
import subprocess
import sys
import tempfile


def validate(report):
    partitions = {32: 97, 64: 49, 128: 25, 256: 13, 1024: 4, 0: 15}
    expected = {(c, mode, q) for c in (1, 2, 6)
                for mode in ("off", "left", "mono", "swap") for q in partitions}
    sizes, digests = set(), {}
    for row in csv.DictReader(io.StringIO(report)):
        key = int(row.pop("main")), row.pop("sidechain")
        quantum = int(row.pop("quantum"))
        expected.remove((*key, quantum))
        digest = row.pop("pcm_digest")
        if len(digest) != 16 or not int(digest, 16) or digests.setdefault(key, digest) != digest:
            raise ValueError(f"{key}: inconsistent PCM across partitions")
        sizes.add(int(row.pop("shared_bytes")))
        want = dict(blocks=partitions[quantum], frames=3077, notes=22, points=66, parent_bulk_bytes=0)
        if {k: int(v) for k, v in row.items()} != want:
            raise ValueError(f"{key}: {row} != {want}")
    if expected or len(set(digests.values())) != 12:
        raise ValueError(f"Missing routes or indistinguishable outputs: {expected}")
    if len(sizes) != 1 or not 0 < sizes.pop() <= 512 * 1024:
        raise ValueError("Unexpected shared memory footprint")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--ubsan", action="store_true", help="undefined behavior checks")
    args = parser.parse_args()
    src = Path(__file__).resolve().parent
    flags = [os.environ.get("CXX", "c++"), "-std=c++17", "-Wall", "-Wextra", "-Werror",
             "-O2", "-ffp-contract=off", "-fno-builtin-memcpy", "-fno-builtin-memmove",
             "-isystem", src.parents[2] / "libs" / "vst3"]
    if args.ubsan:
        flags += ["-fsanitize=undefined", "-fno-sanitize-recover=all"]
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    with tempfile.TemporaryDirectory(prefix="lab-vst-pins-") as work:
        env = dict(PATH=os.environ.get("PATH", os.defpath), HOME=work, TMPDIR=work, LC_ALL="C")

        def command(argv):
            return subprocess.check_output(argv, cwd=work, env=env, text=True, timeout=30)

        objects = []
        for name in ("ring", "vst_ipc", "pin_probe"):
            objects.append(name + ".o")
            command([*flags, "-c", src / (name + ".cc"), "-o", objects[-1]])
        command([*flags, *objects, "-Wl,-z,now,--wrap=memcpy,--wrap=memmove", "-o", "pins"])
        report = command(["./pins"])
        validate(report)
        sys.stdout.write(report)


if __name__ == "__main__":
    main()
