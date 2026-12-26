#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Verify VST3 snapshot recovery and bounded fallback against uninterrupted PCM."""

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
    expected = {(q, mode) for q in (32, 64, 128, 256, 1024, 0)
                for mode in ("boundary", "torn", "stalled")}
    hashes = {}
    for row in csv.DictReader(io.StringIO(report)):
        q, mode = int(row.pop("quantum")), row.pop("fault")
        expected.remove((q, mode))
        digest = row.pop("reference")
        if len(digest) != 16 or not int(digest, 16) or hashes.setdefault(q, digest) != digest:
            raise ValueError(f"{q}: inconsistent uninterrupted reference")
        # Independent totals for the irregular sequence, including the 1-frame tail.
        start, end = (2 * q, 8 * q) if q else (158, 1553)
        lost = mode != "boundary"
        replay = (2 * q if q else 273) if lost else 0
        want = dict(snapshot=2, checkpoint_frame=start, replay_frames=replay,
                    resumed_frames=end - start - replay, silent_frames=(q or 256) if lost else 0,
                    probes=64 if lost else 0, allocations=0)
        if {k: int(v) for k, v in row.items()} != want:
            raise ValueError(f"{q} {mode}: {row} != {want}")
    if expected or len(set(hashes.values())) != 6:
        raise ValueError(f"Missing reports or repeated input: {expected}")


def run(probe, verify, description):
    parser = argparse.ArgumentParser(description=description)
    parser.add_argument("--ubsan", action="store_true", help="undefined behavior checks")
    args = parser.parse_args()
    src = Path(__file__).resolve().parent
    flags = [os.environ.get("CXX", "c++"), "-std=c++17", "-Wall", "-Wextra", "-Werror",
             "-O2", "-ffp-contract=off", "-isystem", src.parents[2] / "libs" / "vst3"]
    if args.ubsan:
        flags += ["-fsanitize=undefined", "-fno-sanitize-recover=all"]
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    with tempfile.TemporaryDirectory(prefix="lab-checkpoint-") as work:
        env = dict(PATH=os.environ.get("PATH", os.defpath), HOME=work, TMPDIR=work, LC_ALL="C")

        def command(argv):
            return subprocess.check_output(argv, cwd=work, env=env, text=True, timeout=30)

        objects = []
        for name in ("ring", "vst_ipc"):
            objects.append(name + ".o")
            command([*flags, "-c", src / (name + ".cc"), "-o", objects[-1]])
        wrapped = ("malloc", "calloc", "realloc", "aligned_alloc", "_Znwm", "_Znam",
                   "_ZnwmSt11align_val_t", "_ZnamSt11align_val_t")
        command([*flags, src / probe, *objects, "-Wl,-z,now",
                 *[f"-Wl,--wrap={s}" for s in wrapped], "-o", "checkpoint"])
        report = command(["./checkpoint"])
        verify(report)
        sys.stdout.write(report)


if __name__ == "__main__":
    run("checkpoint_probe.cc", validate, __doc__)
