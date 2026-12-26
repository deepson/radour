#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Fixed Windows-3 VST2 ABBA. Dry build unless --execute. --verify reads sidecars only."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
from statistics import median
import sys
import tempfile

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import series
import studio_runtime as runtime

runner = runtime.runner
require = runner.require
MANIFEST = "9bf4244c3984621a8a4f5c7221b40be13808ee2c63f2542e0f3c18826427cec8"
VERSION = "5.1.1-72-g7529c2d6"
PACKAGES = ["wine-staging-11.22-1", "yabridge-7529c2d6", "yabridgectl-7529c2d6"]
BLOCK, RATE, CYCLES = 128, 48000, 10000
ORDER = [list(row) for row in runner.sequence("AB", 2)]
STOCK = {"libyabridge-vst2.so": "b4412de09e5c5838ac6172efeb1259cb0824d21a459e9017ea35568ba67d4bde",
         "libyabridge-chainloader-vst2.so": "b4533abe7eb6a1699fec7d3bb8343c8a7c72f6da23f6305b03fde33dbe7e41bf",
         "yabridge-host.exe.so": "bc77ce66e45c9b4786b6761efd703cd044509ee23b94eaad8607e3841ef451e5"}
OBSERVATION = {"pss": True, "rss": True, "thread_snapshot": True, "sleep_ms": 50}


def observer_bytes():
    """Add RSS to the disposable observer only. One read of the same rollup per host."""
    raw = series.read(HERE / "observer.py")
    require(hashlib.sha256(raw).hexdigest() == runner.SOURCES["observer.py"], "unreviewed observer")
    source = raw.decode("utf-8")
    for before, after in (
        ("total = hosts = inaccessible = 0", "total = rss = hosts = inaccessible = 0"),
        ('total += next(int(line.split()[1]) for line in stream if line.startswith(b"Pss:"))',
         '''fields = {line.split()[0]: int(line.split()[1]) for line in stream
                          if line.startswith((b"Rss:", b"Pss:"))}
                total += fields[b"Pss:"]
                rss += fields[b"Rss:"]'''),
        ("except (OSError, StopIteration, ValueError):", "except (OSError, KeyError, ValueError, IndexError):"),
        ('"inaccessible": inaccessible}', '"rss_kib": rss if hosts and pss_available else None, "inaccessible": inaccessible}'),
    ):
        require(source.count(before) == 1, "unexpected observer source")
        source = source.replace(before, after)
    compile(source, "observer.py", "exec")
    return source.encode()


def settings():
    return {"schema": 2, "experiment": "windows-3-vst2-abba", "runtime_files": 1808,
            "runtime_sha256": MANIFEST, "bridge_inventory_sha256": runtime.DEVELOPMENT,
            "packages": PACKAGES, "version": VERSION, "stock_sha256": STOCK, "series": ORDER,
            "sample_rate": RATE, "instances": 4, "block_size": BLOCK, "cycles": CYCLES,
            "observation": OBSERVATION, "observer_sha256": hashlib.sha256(observer_bytes()).hexdigest(),
            "xvfb_sha256": runner.XVFB_SHA, "header_sha256": runner.HEADER_SHA,
            "source_sha256": runner.SOURCES, "auto_grouping_allowed": False}


def stage(studio, xvfb, temp):
    runner.regular(studio / "share/dawlab/runtime.json")
    require(runner.sha(studio / "share/dawlab/runtime.json") == MANIFEST, "expected windows-3")
    require(list(runtime.packages(studio)) == PACKAGES, "unexpected bridge packages")
    runner.stage(xvfb, temp / "Xvfb", runner.XVFB_SHA, 0o755)
    require(runtime.runtime(studio, temp) == 1808, "incomplete runtime")
    for name, digest in STOCK.items():
        require(runner.sha(temp / "runtime/yabridge" / name) == digest, "unexpected staged bridge")
    build, idx = runner.controls(temp, BLOCK)
    require(idx["sha256"]["Gain64.dll"] == runner.GAIN_SHA, "wrong fixture")
    (temp / "observer.py").write_bytes(observer_bytes())
    (temp / "passwd").write_text(f"probe:x:{os.getuid()}:{os.getgid()}:Probe:/profile:/bin/false\n")
    (temp / "group").write_text(f"probe:x:{os.getgid()}:\n")
    (temp / "isolated.toml").write_text('["Gain.so"]\n')
    (temp / "shared.toml").write_text('["Gain.so"]\ngroup = "lab-gain-probe"\n')
    control = {k: v for k, v in idx["runs"][0].items() if k != "file"}
    control["case"] = list(control["case"])
    return build, {**settings(), "executed": False, "runs": [], "native_control": control,
                   "fixture_sha256": idx["sha256"]}


def evidence(log, mode):
    versions = re.findall(r"Initializing yabridge version (\S+)", log)
    hosts = re.findall(r"Initializing yabridge host version (\S+)", log)
    wines = re.findall(r"wine version: +'([^'\n]*)'", log)
    require(versions == [VERSION] * 8 and wines == ["11.22 (Staging)"] * 8
            and 1 <= len(hosts) <= 8 and set(hosts) == {VERSION}, "mixed or missing runtime versions")
    samples, = [series.decode(line[13:]) for line in log.splitlines() if line.startswith("LAB_OBSERVER ")]
    rss = []
    for sample in samples:
        value = sample["rss_kib"]
        require((value is None) == (sample["pss_kib"] is None), "unpaired RSS and PSS")
        if value is not None:
            rss.append(series.number(value, sample["pss_kib"]))
    return {"host_init_records": len(hosts), "hosts_rss_peak_kib": max(rss, default=None),
            "rss_samples": len(rss), "expected_hosts": 4 if mode == "isolated" else 1}


def checked_run(directory, row, pair, slot, mode):
    data = series.verify_run(directory, row, pair, slot, mode, BLOCK, CYCLES,
                             pss_enabled=True, take_snapshot=True)
    file = directory / data["file"]
    raw = series.decode(series.read(file))
    log = series.read(file.with_suffix(".log")).decode(errors="replace")
    extra = evidence(log, mode)
    wake = series.ordered_stats(raw["wake"], CYCLES)
    require(data["processing_ns"] and all(metric.keys() == series.QUANTILES.keys()
            for metric in (wake, data["processing_ns"], data["finish_ns"])), "incomplete timing")
    return {**data, **extra, "wake_ns": wake, "p999_ns": data["finish_ns"]["p999"],
            "snapshot_complete": series.snapshot_complete(data)}


def comparison(report):
    rows = report["runs"]
    result = series.group(BLOCK, CYCLES, rows, pss_enabled=True, take_snapshot=True)
    del result["runs"]
    delta = result["median_paired_delta_shared_minus_isolated"]
    confirmed = all(r["host_count_confirmed"] and r["snapshot_complete"] for r in rows)
    valid = confirmed and all(series.complete_pss(r) and r["rss_samples"] == r["samples"] for r in rows)
    result["hosts_confirmed"] = confirmed
    result["memory_complete"] = valid
    result["auto_grouping_allowed"] = False
    if not valid:
        result["limitations"]["memory"] = "Неполная проверка состава процессов или памяти. Сравнение памяти отключено."
        delta["hosts_pss_peak_kib"] = None
    pairs = [(rows[0], rows[1]), (rows[3], rows[2])]
    delta["wake_p999_ns"] = median(b["wake_ns"]["p999"] - a["wake_ns"]["p999"] for a, b in pairs)
    delta["hosts_rss_peak_kib"] = (median(b["hosts_rss_peak_kib"] - a["hosts_rss_peak_kib"]
                                          for a, b in pairs) if valid else None)
    result["modes"] = {}
    for mode in runner.HOSTING:
        runs = [r for r in rows if r["confirmed_mode"] == mode]
        result["modes"][mode] = {
            "blocks": CYCLES * len(runs), "deadline_misses": sum(r["deadline_misses"] for r in runs),
            "p999_ns_by_run": {k: [r[k + "_ns"]["p999"] for r in runs] for k in ("wake", "processing", "finish")},
            "peak_kib_by_run": {k: [r[f"hosts_{k}_peak_kib"] for r in runs] if valid else None
                                for k in ("rss", "pss")}}
    return {**result, "pcm_and_state_verified": True, **series.reference(BLOCK, CYCLES)}


def encode(data):
    return (json.dumps(data, ensure_ascii=False, sort_keys=True, indent=2, allow_nan=False) + "\n").encode()


def validate(directory, report):
    series.match(report, {**settings(), "executed": True})
    series.match(report["fixture_sha256"], {"Gain64.dll": runner.GAIN_SHA})
    control = report["native_control"]
    series.match(control, {"case": [RATE, BLOCK, 4, 128], "pcm_sha256": series.reference(BLOCK, 128)["pcm_sha256"]})
    series.scheduler(control["policy"])
    rows = report["runs"]
    require(len(rows) == len(ORDER), "incomplete ABBA")
    for row, args in zip(rows, ORDER):
        require(encode(row) == encode(checked_run(directory, row, *args)), "sidecar mismatch")
    require(len({row["log_sha256"] for row in rows}) == len(ORDER), "repeated log")
    return comparison(report)


def verify(directory):
    report = series.decode(series.read(directory / "report.json"))
    result = validate(directory, report)
    require(series.read(directory / "comparison.json") == encode(result), "comparison mismatch")
    return result


def run(studio, xvfb, out, execute=False):
    studio = studio.resolve(strict=True)
    require(type(execute) is bool and not out.resolve().is_relative_to(studio), "invalid execution or output")
    out.mkdir(mode=0o700)
    out = out.resolve(strict=True)
    with tempfile.TemporaryDirectory(dir=out, prefix="stage-") as work:
        temp = Path(work)
        build, report = stage(studio, xvfb, temp)
        if execute:
            for pair, slot, mode in ORDER:
                print(f"{pair}/{slot} {mode}", file=sys.stderr, flush=True)
                row = runner.run_one(temp, out, build, pair, slot, mode, BLOCK, CYCLES, thread_snapshot=True)
                report["runs"].append(checked_run(out, row, pair, slot, mode))
            report["executed"] = True
            (out / "comparison.json").write_bytes(encode(validate(out, report)))
        (out / "report.json").write_bytes(encode(report))
    return verify(out) if execute else report


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    for name in ("studio", "xvfb", "out", "verify"):
        cli.add_argument("--" + name, type=Path)
    cli.add_argument("--execute", action="store_true")
    args = cli.parse_args()
    inputs = (args.studio, args.xvfb, args.out)
    if args.verify and not any(inputs) and not args.execute:
        result = verify(args.verify)
    elif not args.verify and all(inputs):
        result = run(*inputs, execute=args.execute)
    else:
        cli.error("--verify DIR or --studio DIR --xvfb FILE --out NEW_DIR [--execute]")
    print(encode(result).decode(), end="")
