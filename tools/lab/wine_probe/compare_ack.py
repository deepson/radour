#!/usr/bin/python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Compare two pinned native yabridge variants in disposable Wine prefixes."""
import argparse
import importlib.util
import json
import os
import re
from pathlib import Path
import tempfile

spec = importlib.util.spec_from_file_location("probe", Path(__file__).with_name("runner.py"))
runner = importlib.util.module_from_spec(spec)
spec.loader.exec_module(runner)
require = runner.require
LIB = "libyabridge-vst2.so"
KNOWN = {
    "baseline": "ff2c00459aa1fbbec4cde6c1f4f71daaaed09195d3f70bd9dfad1f2cbb30e041",
    "split": "eca36e628805f03af301b648feb96d5c7c45ed0bfd20372ea00993d055bb5665",
}


TRACE = {
    "baseline": "23863c0880f03e79e61e05bd7ead0d1b79d1cff44e60175f3684447a659e66bf",
    "split": "b6fbdda4f97e3ab1d96228c945d6eda47159d2a17893e25de183a7db16825c21",
}


def trace_log(temp):
    # The observer creates /tmp/host.log inside the private tmpfs. Tracing
    # writes to stderr while the bridge reopens /dev/stderr independently.
    # Have both descriptors append, or counters overwrite host evidence.
    path = temp / "observer.py"
    require(runner.sha(path) == runner.SOURCES["observer.py"], "unexpected observer")
    source = path.read_text()
    old = 'with path.open("xb") as err,'
    require(source.count(old) == 1, "unexpected caller log")
    path.write_text(source.replace(old, 'with os.fdopen(os.open(path, os.O_CREAT | os.O_EXCL | os.O_WRONLY | os.O_APPEND, 0o600), "wb") as err,'))
    return runner.sha(path)


def counters(log):
    pairs = re.findall(r"^LAB_VST2_ACK registered=(\d+) ready=(\d+) other=(\d+) error_or_hup=(\d+)$",
                       log, re.M)
    require(len(pairs) == log.count("LAB_VST2_ACK") == 8 and all(x[0] == "1" for x in pairs),
            "missing or incomplete ACK counters")
    return [dict(zip(("registered", "ready", "other", "error_or_hup"), map(int, fields))) for fields in pairs]


def run(studio, pair, xvfb, out, mode="isolated", cycles=128, pairs=1, block=128,
        execute=False, reverse=False, trace=False):
    require(not trace or mode == "isolated", "trace needs separate hosts")
    variants = TRACE if trace else KNOWN
    runner.workload(block, cycles, None)
    require(mode in runner.HOSTING and 1 <= pairs <= 5, "invalid mode or pairs")
    require(not out.resolve().is_relative_to(studio.resolve()), "output inside Studio")
    require(not out.resolve().is_relative_to(pair.resolve()), "output inside binaries")
    out.mkdir(mode=0o700)
    out = out.resolve(strict=True)
    with tempfile.TemporaryDirectory(dir=out, prefix="stage-") as directory:
        temp = Path(directory)
        runner.stage(xvfb, temp / "Xvfb", runner.XVFB_SHA, 0o755)
        files = runner.runtime(studio.resolve(strict=True), temp)
        build, idx = runner.controls(temp, block)
        (temp / "passwd").write_text(f"probe:x:{os.getuid()}:{os.getgid()}:Probe:/profile:/bin/false\n")
        (temp / "group").write_text(f"probe:x:{os.getgid()}:\n")
        (temp / "isolated.toml").write_text('["Gain.so"]\n')
        (temp / "shared.toml").write_text('["Gain.so"]\ngroup = "lab-gain-probe"\n')
        # Never change an installed file. The temporary copy of the stock
        # library is moved outside all mount points. Both test libraries
        # have to match before *any* Wine client is started.
        dst = temp / "runtime/yabridge" / LIB
        original = runner.sha(dst)
        dst.rename(temp / "factory.so")
        for key, digest in variants.items():
            runner.stage(pair / key / LIB, temp / (key + ".so"), digest, 0o755)
        report = {"schema": 1, "executed": False, "runtime_files": files, "stock": original,
                  "variants": variants, "trace": trace, "mode": mode, "sample_rate": 48000, "block": block,
                  "cycles": cycles, "pairs": pairs, "fixture": idx["sha256"], "runs": []}
        if trace:
            report["trace_observer_sha256"] = trace_log(temp)
        if execute:
            for n in range(pairs):
                order = list(variants)
                if (n % 2 == 1) != reverse:
                    order.reverse()
                for slot, key in enumerate(order, 1):
                    runner.stage(temp / (key + ".so"), dst, variants[key], 0o755)
                    row = runner.run_one(temp, out, build, n+1, slot, mode, block, cycles,
                                         no_pss=True, thread_snapshot=True)
                    require(runner.sha(dst) == variants[key], "test library changed")
                    dst.rename(temp / f"used-{n}-{slot}.so")
                    data = json.loads((out / f"{n+1:02d}-{slot}-{mode}.json").read_bytes())
                    row.update(variant=key, processing=data["processing"], wake=data["wake"], finish=data["finish"])
                    if trace:
                        log = out / f"{n+1:02d}-{slot}-{mode}.log"
                        row["counters"] = counters(log.read_text(errors="replace"))
                    report["runs"].append(row)
                    print(n+1, slot, key, row["processing"], row["finish"], row["deadline_misses"], flush=True)
            require(len({(r["pcm_sha256"], r["state_sha256"]) for r in report["runs"]}) == 1,
                    "inconsistent output or state")
            report["executed"] = True
        (out / "report.json").write_text(json.dumps(report, indent=2, sort_keys=True) + "\n")
        return report


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    for name in ("studio", "pair", "xvfb", "out"):
        cli.add_argument("--"+name, type=Path, required=True)
    cli.add_argument("--mode", choices=tuple(runner.HOSTING), default="isolated")
    cli.add_argument("--pairs", type=int, default=1)
    cli.add_argument("--block", type=int, default=128)
    cli.add_argument("--cycles", type=int, default=128)
    cli.add_argument("--reverse", action="store_true")
    cli.add_argument("--execute", action="store_true")
    cli.add_argument("--trace", action="store_true", help="diagnostics only, separate from speed comparisons")
    run(**vars(cli.parse_args()))
