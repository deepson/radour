# SPDX-License-Identifier: GPL-3.0-or-later
"""Benchmark MCPCues::query on Linux with TestUI and Dummy, no JSON or sockets.

Each case runs in a new process. The first page fills the cache, subsequent
pages use its version and the final request locates the first returned cue.
owner_us covers all GLib dispatches during the call, excluding poll. Worker
and owner times overlap. RSS and peak RSS are process-wide, with a baseline
after installing the synthetic XML. The peak includes session setup.
"""
import argparse
import csv
import math
from pathlib import Path
import sys

CASES = ("compact", "padded", "dense")
FIELDS = ("cues", "document_bytes", "trial", "wall_us", "worker_cpu_us",
          "owner_us", "owner_cpu_us", "dispatches", "max_dispatch_us",
          "baseline_rss_kib", "baseline_peak_kib", "rss_kib", "peak_kib")


def parse(output, case, pages):
    rows = []
    for line in output.splitlines():
        if not line.startswith("PAGE "):
            continue
        values = line.split()[1:]
        if len(values) != len(FIELDS):
            raise ValueError(f"Malformed probe result: {line}")
        row = dict(zip(FIELDS, map(int, values)))
        i = len(rows)
        if row["trial"] != i or row["dispatches"] < 1:
            raise ValueError(f"Missing request or GLib dispatch: {line}")
        if row["cues"] != (100000 if case == "dense" else 12000):
            raise ValueError(f"Unexpected document: {line}")
        if case != "compact" and row["document_bytes"] != 32 * 1024**2:
            raise ValueError(f"Expected 32 MiB: {line}")
        phase = "cold" if i == 0 else "locate" if i == pages else "warm"
        rows.append(dict(case=case, phase=phase, **row))
    if len(rows) != pages + 1:
        raise ValueError(f"{case}: got {len(rows)} results, expected {pages + 1}")
    return rows


def report(rows):
    first, last = rows[0], rows[-1]
    print(f"{first['case']}  {first['cues']} cues, {first['document_bytes']} bytes")
    print(f"  RSS before/after cold, process peak (MiB): {first['baseline_rss_kib']/1024:.1f}"
          f" / {first['rss_kib']/1024:.1f} / {last['peak_kib']/1024:.1f}")
    print("  milliseconds           cold    warm p50    warm p95    warm max     locate")
    for field in ("wall_us", "worker_cpu_us", "owner_us", "owner_cpu_us", "max_dispatch_us"):
        warm = sorted(r[field] for r in rows[1:-1])
        values = (first[field], warm[math.ceil(.5 * len(warm)) - 1],
                  warm[math.ceil(.95 * len(warm)) - 1], warm[-1], last[field])
        print(f"  {field[:-3]:14}" + "".join(f"{n / 1000:12.3f}" for n in values))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--csv", type=Path, required=True, help="new file for raw measurements")
    parser.add_argument("--pages", type=int, default=60, help="pages of 100 rows, including first (2-60)")
    parser.add_argument("--cases", nargs="+", choices=CASES, default=CASES)
    args = parser.parse_args()
    if not 2 <= args.pages <= 60:
        parser.error("--pages must be between 2 and 60")
    sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
    from test_mcp_cues import probe

    with probe("tools/lab/perf/mcp_pages.cc") as run, args.csv.open("x", newline="") as out:
        writer = csv.DictWriter(out, fieldnames=("case", "phase") + FIELDS)
        writer.writeheader()
        for case in args.cases:
            rows = parse(run(case, str(args.pages), capture=True, timeout=120), case, args.pages)
            writer.writerows(rows)
            out.flush()
            report(rows)


if __name__ == "__main__":
    main()
