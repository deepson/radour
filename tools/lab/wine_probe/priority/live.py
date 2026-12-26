#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Run the pinned instrumentation build in an ephemeral VST2 sandbox. No system RT changes."""
import argparse
import json
from pathlib import Path
import sys
import tempfile

HERE = Path(__file__).resolve().parent
sys.path[:0] = [str(HERE), str(HERE.parent)]
import current_probe as current
import report

runner = current.runner
require = runner.require
MODULE = "yabridge-host.exe.so"
DIAGNOSTIC = "32f77304831237a07cb268afbf4103e5892ee446bb5d3c239fb0101b8c7d5276"


def measurement(log, mode, cycles):
    lines = log.splitlines()
    report_text = list(report.explain(lines))
    records = [json.loads(line.partition(report.MARK)[2]) for line in lines if report.MARK in line]
    require(sorted(r["blocks"] for r in records) == [12] * 4 + [cycles + 32] * 4, "incomplete DSP accounting")
    require(all(r["startup"]["attempts"] == 1 for r in records), "incomplete priority evidence")
    verified = current.evidence(log, mode)
    return dict(records=records, report=report_text, **verified)


def observer(temp):
    # The shared process can outlive the plugin which started its logger.
    # Collect close reports through a separate private tmpfs in each run.
    source = current.observer_bytes().decode()
    before = "    interval.touch(exist_ok=False)"
    after = "    sys.stderr.buffer.flush()"
    require(source.count(before) == source.count(after) == 1, "unexpected observer")
    source = source.replace(before, before + """
    events = Path("/tmp/lab-vst2-rt.jsonl")
    os.close(os.open(events, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600))
""").replace(after, """
    if events.stat().st_size > 65536:
        raise RuntimeError("oversized priority log")
    for record in events.read_bytes().splitlines():
        sys.stderr.buffer.write(b"LAB_VST2_RT " + record + bytes([10]))
    sys.stderr.buffer.flush()
""")
    compile(source, "observer.py", "exec")
    (temp / "observer.py").write_text(source)


def main(args):
    studio = args.studio.resolve(strict=True)
    require(not args.out.resolve().is_relative_to(studio), "output inside application")
    args.out.mkdir(mode=0o700)
    out = args.out.resolve(strict=True)
    cycles = 512 if args.smoke else 4608
    data = {"schema": 1, "executed": False, "runtime": current.MANIFEST,
            "diagnostic": DIAGNOSTIC, "cycles": cycles, "modes": {}}
    with tempfile.TemporaryDirectory(dir=out) as name:
        temp = Path(name)
        build, _ = current.stage(studio, args.xvfb, temp)
        # Keep the original kit immutable. Only substitute the reviewed VST2
        # Winelib diagnostic in the disposable, already validated stage.
        module = temp / "runtime/yabridge" / MODULE
        require(runner.sha(module) == current.STOCK[MODULE], "unknown original")
        module.rename(temp / "factory.so")
        runner.stage(args.host / MODULE, module, DIAGNOSTIC, 0o755)
        observer(temp)
        if args.execute:
            for i, mode in enumerate(("isolated", "shared"), 1):
                measured = runner.run_one(temp, out, build, 1, i, mode, current.BLOCK, cycles, thread_snapshot=True)
                require(measured["host_count_confirmed"], "host count changed")
                log = out / f"01-{i}-{mode}.log"
                result = measurement(log.read_text(errors="replace"), mode, cycles)
                data["modes"][mode] = dict(measured, **result, log_sha256=runner.sha(log))
                print(mode, *result["report"], sep="\n", flush=True)
            data["executed"] = True
        (out / "diagnostic.json").write_bytes(current.encode(data))


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    for name in ("studio", "host", "xvfb", "out"):
        cli.add_argument("--" + name, required=True, type=Path)
    cli.add_argument("--execute", action="store_true")
    cli.add_argument("--smoke", action="store_true")
    main(cli.parse_args())
