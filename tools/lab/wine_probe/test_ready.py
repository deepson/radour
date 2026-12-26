#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Build a trusted native fixture locally and verify ten alternating runs."""
import argparse
from collections import defaultdict
import hashlib
import json
from pathlib import Path
from statistics import median
import subprocess
import tempfile

HERE = Path(__file__).resolve().parent


def verify(rows, reverse):
    expected = [(order, lines, layout) for order in ("controlled", "concurrent")
                for lines in (0, 256) for layout in (("split", "mixed") if reverse else ("mixed", "split"))]
    if [(r["order"], r["lines_checked"], r["context"]) for r in rows] != expected:
        raise ValueError("unexpected workload")
    for row in rows:
        forced = row["order"] == "controlled"
        split = row["context"] == "split"
        if row["ack_checked"] != 32768 or ((forced or split) and row["ack_ready_in_logger"] != (
                0 if split else 32768)):
            raise ValueError("invalid signal or unexpected readiness count")
        if forced and row["log_ready_including_stop"] != row["lines_checked"] + 1:
            raise ValueError("unexpected controlled log count")


def measure(work):
    results = defaultdict(list)
    with tempfile.TemporaryDirectory(dir=work, prefix="ready-") as directory:
        path = Path(directory)
        env = {"HOME": directory, "TMPDIR": directory, "PATH": "/usr/bin:/bin", "LC_ALL": "C"}
        binary = path / "probe"
        subprocess.run(["/usr/bin/g++", "-std=c++20", "-pthread", "-O2", "-Wall", "-Wextra", "-Werror",
                        "-I", HERE, HERE / "ready_probe.cc", "-o", binary], cwd=path, env=env,
                       check=True, timeout=60, stdin=subprocess.DEVNULL)
        for i in range(10):
            raw = subprocess.check_output([binary] + (["--reverse"] if i%2 else []), cwd=path, env=env,
                                          timeout=15, stdin=subprocess.DEVNULL)
            rows = list(map(json.loads, raw.splitlines()))
            verify(rows, bool(i%2))
            for row in rows:
                key = row["order"], row["lines_checked"], row["context"]
                results[key].append(row)
        print(json.dumps({"asio": rows[0]["asio"], "boost": rows[0]["boost"], "repeats": 10,
                          "binary_sha256": hashlib.sha256(binary.read_bytes()).hexdigest()}))
    for (order, lines, layout), rows in sorted(results.items()):
        summary = {"order": order, "messages": lines, "context": layout}
        for field in ("ack_ready_in_logger", "worker_nvcsw", "worker_cpu_ns"):
            numbers = [r[field] for r in rows]
            summary[field] = [min(numbers), median(numbers), max(numbers)]
        print(json.dumps(summary))


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--work", type=Path, required=True)
    measure(cli.parse_args().work.resolve(strict=True))
