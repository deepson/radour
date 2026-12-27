#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Summarize complete paired arms only. Keep the unpooled per-run tail latencies."""
import argparse
import json
from pathlib import Path
from statistics import median
from types import SimpleNamespace
from paired import schedule, verify


def summarize(rows):
    pss = [r["pss_kib"] for r in rows]
    def total(key):
        return sum(r[key] for r in rows) if all(r.get(key) is not None for r in rows) else None
    return dict(pairs=len(rows), seconds=sum(r["seconds"] for r in rows),
                late_replies=total("late_replies"), skipped_calls=total("skipped_calls"),
                rejected_arms=sum(not r.get("valid", True) for r in rows),
                mismatched_blocks=sum(r.get("mismatches", 0)-r.get("warmup_mismatches", 0) for r in rows),
                blocks=sum(r["cycles"] for r in rows), xruns=sum(r["xruns"] for r in rows),
                deadline_misses=sum(r["deadline_misses"] for r in rows),
                median_pss_kib=median(pss) if None not in pss else None,
                median_processing_ns={k: median(r["processing_ns"][k] for r in rows)
                                      for k in ("p50", "p99", "p999")},
                worst_p999_ns=max(r["processing_ns"]["p999"] for r in rows),
                max_ns=max(r["processing_ns"]["max"] for r in rows),
                policies=sorted({(w["policy"], w["priority"]) for r in rows for w in r["active_dsp"]}),
                caller=sorted({(r["scheduler_before"]["policy"], r["scheduler_before"]["priority"])
                               for r in rows}),
                latency_samples=sorted({r["latency_samples"] for r in rows}),
                shm_channel_copies=sum(r["shm_channel_copies"] for r in rows))


def paired_changes(pairs):
    """Compare within each accepted AB/BA pair before aggregating.

    The difference of two medians can have the opposite sign. Each delta
    uses the same direction regardless of the order of the two runs.
    """
    def changes(get):
        diff = []
        for pair in pairs:
            a, b = get(pair["isolated"]), get(pair["grouped"])
            if a is None or b is None:
                return None
            diff.append(b - a)
        return dict(median=median(diff), lower=sum(x < 0 for x in diff),
                    equal=diff.count(0), higher=sum(x > 0 for x in diff))

    result = {k: changes(lambda r: r.get(k)) for k in (
        "pss_kib", "deadline_misses", "xruns", "late_replies", "skipped_calls")}
    result["processing_ns"] = {k: changes(lambda r: r["processing_ns"][k])
                               for k in ("p50", "p99", "p999", "max")}
    return dict(pairs=len(pairs), **result)


def report(directory, seconds=300, pairs=5, blocks=(128, 64)):
    identity = None
    results = {}
    deltas = {}
    attempts = {}
    pending = []
    for block in blocks:
        control = directory/f"{block}-control-00-native.json"
        if not control.exists():
            pending.append(control.name)
            continue
        native = json.loads(control.read_bytes())
        identity = identity or native["identity"]
        opt = SimpleNamespace(block=block, cycles=(48000*seconds+block-1)//block, gui=False,
                              record_flag=native.get("record_flag", False))
        verify(native, "native", opt, identity, None)
        for view in ("closed", "open"):
            opt.gui = view == "open"
            files = {}
            previous_end = 0
            for number, mode in schedule(pairs):
                path = directory/f"{block}-{view}-{number:02d}-{mode}.json"
                negative = path.with_name("rejected-"+path.name)
                if not path.exists() and not negative.exists():
                    pending.append(path.name)
                    continue
                if path.exists() and negative.exists():
                    raise ValueError(f"{path}: conflicting evidence")
                row = json.loads((negative if negative.exists() else path).read_bytes())
                verify(row, mode, opt, identity, native, rejected=negative.exists())
                if row["pair"] != number or row["started_unix_ns"] < previous_end:
                    raise ValueError(f"{path}: wrong pair or run order")
                previous_end = row["ended_unix_ns"]
                files.setdefault(number, {})[mode] = row
            complete = [pair for pair in files.values() if len(pair) == 2]
            if complete:
                attempts[f"{block}-{view}"] = {
                    mode: summarize([p[mode] for p in complete]) for mode in ("isolated", "grouped")}
            complete = [p for p in complete if all(r.get("valid", True) for r in p.values())]
            if complete:
                results[f"{block}-{view}"] = {
                    mode: summarize([p[mode] for p in complete]) for mode in ("isolated", "grouped")}
                deltas[f"{block}-{view}"] = paired_changes(complete)
    rejected = []
    for path in sorted(directory.glob("rejected-*.json")):
        row = json.loads(path.read_bytes())
        rejected.append(dict(file=path.name, reason=row["reason"], pair=row["pair"],
                             backend=row["backend"], gui=row["gui"]))
    return dict(coverage_complete=not pending, complete=not pending and not rejected,
                clean=not pending and not rejected, attempts=attempts,
                rejected=rejected, pending=pending, paired=results, grouped_minus_isolated=deltas)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--blocks", type=int, nargs="+", choices=(64, 128, 256, 512, 1024), default=[128, 64])
    parser.add_argument("--seconds", type=int, default=300)
    parser.add_argument("--pairs", type=int, default=5)
    opt = parser.parse_args()
    if not 1 <= opt.pairs <= 100 or opt.seconds < 1:
        parser.error("choose 1..100 pairs and a positive duration")
    print(json.dumps(report(opt.directory, opt.seconds, opt.pairs, opt.blocks), indent=2))
