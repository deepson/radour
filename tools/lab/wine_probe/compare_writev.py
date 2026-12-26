#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""ABBA for two locally built native VST2 modules, same application, Wine and Winelib."""
import argparse
from pathlib import Path
import sys
import tempfile

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import current_probe as current
from current_probe import require, series, runner

LIB = "libyabridge-vst2.so"
MODULES = {"control": "7cfa1b1d273afda488ab8df2e671edcad351e52ad19ac65cabb7e50a396be342", "writev": "53134c81c234ad1b75e3fa503ad44ad040e879aebecf08660476443d1ee5012a"}
BLOCK = 128
CYCLES = 8192
ORDER = [(pair, slot, mode, label) for pair, mode in enumerate(("isolated", "shared"), 1)
         for slot, label in enumerate(("control", "writev", "writev", "control"), 1)]


def evidence(directory, row, pair, slot, mode, label):
    data = series.verify_run(directory, row, pair, slot, mode, BLOCK, CYCLES,
                             pss_enabled=True, take_snapshot=True)
    file = directory / data["file"]
    raw = series.decode(series.read(file))
    extra = current.evidence(series.read(file.with_suffix(".log")).decode(errors="replace"), mode)
    require(series.snapshot_complete(data) and data["host_count_confirmed"], "host count")
    return {**data, **extra, "variant": label, "p999_ns": data["finish_ns"]["p999"],
            "wake_ns": series.ordered_stats(raw["wake"], CYCLES)}


def header():
    return {"schema": 1, "experiment": "paired-vst2-requests", "native": MODULES,
            "control_manifest": current.MANIFEST, "versions": current.PACKAGES,
            "xvfb_sha256": runner.XVFB_SHA, "fixture_sha256": runner.GAIN_SHA,
            "rate": 48000, "cycles": CYCLES, "block": BLOCK, "instances": 4,
            "gui": False, "admit_to_release": False}


def verify(directory):
    raw = series.read(directory / "report.json")
    rows = series.decode(raw)["runs"]
    checked = [evidence(directory, row, *entry) for row, entry in zip(rows, ORDER, strict=True)]
    require(len({x["log_sha256"] for x in checked}) == len(checked), "repeated log")
    require(current.encode({**header(), "runs": checked}) == raw, "report mismatch")
    for x in checked:
        print(x["confirmed_mode"], x["variant"], "processing", x["processing_ns"]["p50"],
              x["processing_ns"]["p999"], "wake", x["wake_ns"]["p999"],
              "finish", x["finish_ns"]["p999"], "misses", x["deadline_misses"])
    return checked


def run(studio, xvfb, pair, out, execute):
    out = out.resolve()
    require(not any(out.is_relative_to(p.resolve()) for p in (studio, pair)), "separate outputs")
    out.mkdir(mode=0o700)
    with tempfile.TemporaryDirectory(dir=out, prefix="stage-") as work:
        temp = Path(work)
        build, _ = current.stage(studio.resolve(strict=True), xvfb.resolve(strict=True), temp)
        target = temp / "runtime/yabridge" / LIB
        target.rename(temp / "original.so")
        for label, digest in MODULES.items():
            runner.stage(pair / label / LIB, temp / (label + ".so"), digest)
        if not execute:
            print("PASS staging only, no Wine execution")
            return
        rows = []
        for i, args in enumerate(ORDER):
            group, slot, mode, label = args
            runner.stage(temp / (label + ".so"), target, MODULES[label], 0o755)
            summary = runner.run_one(temp, out, build, group, slot, mode, BLOCK, CYCLES,
                                     thread_snapshot=True)
            require(runner.sha(target) == MODULES[label], "changed test library")
            target.rename(temp / f"used-{i}.so")
            rows.append(evidence(out, summary, *args))
            print(i + 1, mode, label, rows[-1]["deadline_misses"], flush=True)
        (out / "report.json").write_bytes(current.encode({**header(), "runs": rows}))
        verify(out)


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    for name in ("studio", "xvfb", "pair", "out", "verify"):
        cli.add_argument("--" + name, type=Path)
    cli.add_argument("--execute", action="store_true")
    args = cli.parse_args()
    inputs = (args.studio, args.xvfb, args.pair, args.out)
    if args.verify and not any(inputs) and not args.execute:
        verify(args.verify)
    elif not args.verify and all(inputs):
        run(*inputs, args.execute)
    else:
        cli.error("--verify DIR or --studio DIR --xvfb FILE --pair DIR --out NEW_DIR [--execute]")
