#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Compare the release-mode projection test from two builds. No audio backend."""

import argparse
import csv
import hashlib
from pathlib import Path
import re
from statistics import median
import subprocess


CASES = ("dry", "fades", "automated", "edited")
PATTERN = re.compile(
    r"projection (\w+) first_us=(\d+) p50_us=(\d+) max_us=(\d+) sha256=([a-f0-9]{64})"
)


def run(binary):
    result = subprocess.run(
        [binary, "project_zoom_series", "--ignored", "--nocapture", "--test-threads=1"],
        check=True, stdout=subprocess.PIPE, text=True, timeout=120,
    )
    rows = PATTERN.findall(result.stdout)
    if tuple(row[0] for row in rows) != CASES:
        raise ValueError(f"{binary.name}: missing, extra or unordered projections")
    return rows


def compare(reference, candidate, trials, out):
    table = csv.writer(out, lineterminator="\n")
    table.writerow(["build", "trial", "scenario", "first_us", "p50_us", "max_us", "sha256"])
    timings = {}
    digests = {}
    builds = [("reference", reference), ("candidate", candidate)]
    for name, binary in builds:
        with binary.open("rb") as source:
            print(name, hashlib.file_digest(source, "sha256").hexdigest(), flush=True)
    for i in range(1, trials + 1):
        for name, binary in (builds if i % 2 else builds[::-1]):
            for mode, first, p50, maximum, sha in run(binary):
                table.writerow([name, i, mode, first, p50, maximum, sha])
                out.flush()
                if digests.setdefault(mode, sha) != sha:
                    raise ValueError(f"{name} trial {i}, {mode}: low, high or RMS changed")
                times = (int(first), int(p50), int(maximum))
                timings.setdefault((name, mode), []).append(times)
        print(f"PASS identical low/high/RMS all cases round {i}", flush=True)
    for record, rows in timings.items():
        print(*record, "first/p50/max microseconds, median over trials",
              *(median(c) for c in zip(*rows)))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("reference", type=Path, help="first Cargo test executable")
    parser.add_argument("candidate", type=Path, help="second Cargo test executable")
    parser.add_argument("csv", type=Path, help="new CSV file, kept on mismatch")
    parser.add_argument("--trials", type=int, default=6)
    args = parser.parse_args()
    if args.trials < 1:
        parser.error("--trials must be positive")
    with args.csv.open("x", encoding="utf-8", newline="") as out:
        compare(args.reference.resolve(strict=True), args.candidate.resolve(strict=True),
                args.trials, out)


if __name__ == "__main__":
    main()
