#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""HOST-RT. Unpaced VST2/VST3 process() with two builds of the same host."""
import argparse
from pathlib import Path
import json
import shutil
import statistics
import subprocess as sp
import sys
import tempfile

import benchmark
import paired

HERE = Path(__file__).resolve().parent
LAB = HERE.parent
CLIENTS = ("dawlab-vst2.so", "dawlab-vst3.so")
COMMON = ("dawlab-host-vst2.so", "dawlab-host-vst3.so", "dawlab-wine.exe", "dawlab-wine.exe.so")
FORMATS = ("vst2", "vst3")

SCRIPT = r"""
wine wineboot.exe -i
wineserver -w
base=/profile/wine/drive_c
mkdir -p "$base"/{VstPlugins,VST3}
cp /probe/v2/ClickProbe.dll "$base/VstPlugins/"
cp /probe/v3/ClickProbe3.vst3 "$base/VST3/"
wineserver -p5
while (( $# )); do
    case "$1" in
      A) dir=/dsp ;;
      B) dir=/candidate ;;
      *) exit 2 ;;
    esac
    DAWLAB_HOST_DIR="$dir" PATH="$dir:$PATH" "/probe/$2" "$3" "$4" "$5"
    shift 5
done
"""


def build(probe, host, timing, faults):
    for kind in (2, 3):
        fixture = LAB/"ui_win_probe"
        if kind == 3:
            fixture /= "vst3"
        sp.run([sys.executable, "-B", fixture/"build.py", "--out", probe/f"v{kind}"],
               check=True, stdout=sp.DEVNULL)
    flags = ["g++", "-std=c++20", "-Wall", "-Wextra", "-Werror", "-O2", "-fno-fast-math",
             "-I", benchmark.INCLUDE, "-isystem", benchmark.INCLUDE.parent/"vst3",
             HERE/"process_probe.cc", "-ldl"]
    counters = [f"-Wl,--export-dynamic-symbol={symbol}"
                for symbol in ("sendmsg", "recvmsg", "ppoll", "sched_getparam")]
    if faults:
        from process_faults import fault_modules
        fault_modules(probe)
        counters.append("-DPROBE_FAULTS")
    sp.run([*flags, "-DCOUNT_PROCESS_CALLS", *counters, "-o", probe/"counts"], check=True)
    if timing:
        sp.run([*flags, "-o", probe/"timing"], check=True)
    wrappers = probe/"wrappers"
    contents = wrappers/"ClickProbe3.vst3/Contents"
    (contents/"x86_64-win").mkdir(parents=True)
    (contents/"x86_64-linux").mkdir()
    shutil.copyfile(host/"dawlab-host-vst2.so", wrappers/"ClickProbe.so")
    shutil.copyfile(host/"dawlab-host-vst3.so", contents/"x86_64-linux/ClickProbe3.so")
    (wrappers/"ClickProbe.dll").symlink_to("/profile/wine/drive_c/VstPlugins/ClickProbe.dll")
    (contents/"x86_64-win/ClickProbe3.vst3").symlink_to("/profile/wine/drive_c/VST3/ClickProbe3.vst3")
    (wrappers/"dawlab.toml").write_text('["*"]\n')
    return wrappers


def schedule(block, pairs, cycles):
    for kind in FORMATS:
        for arm in ("AB" if pairs else "A"):
            yield (arm, "counts", kind, block, 1024)
        for i in range(pairs or 0):
            for arm in ("BA" if i % 2 else "AB"):
                yield (arm, "timing", kind, block, cycles)


def identities(paths):
    result = {}
    api = {}
    for arm, host in paths.items():
        result[arm] = {file: paired.digest(host/file) for file in COMMON + CLIENTS}
        for file in CLIENTS:
            out = sp.check_output(["nm", "-D", "--defined-only", host/file], text=True)
            symbols = sorted(s.split()[-1] for s in out.splitlines() if " dawlab_v1_" in s)
            if not symbols or api.setdefault(file, symbols) != symbols:
                raise ValueError(f"{file}: different or missing bridge exports")
    if "B" in result:
        for file in COMMON:
            if result["A"][file] != result["B"][file]:
                raise ValueError(f"{file}: only native clients may differ")
    return result, api


def validate(plan, rows):
    for (arm, phase, kind, block, cycles), row in zip(plan, rows, strict=True):
        if (row["format"] != kind or row["blocks"] != cycles or row["frames"] != block or
                row["skipped"] != 0 or row["warmup"] != 512 or
                row["checked_samples"] != (cycles+row["warmup"])*2*block):
            raise ValueError("missing DSP or unexpected probe result")
        if phase == "counts":
            c = row["calls"]
            if (min(c["sendmsg"], c["recvmsg"]-c["eagain"]) < cycles or
                    c["tx"] != cycles*192 or c["rx"] != cycles*192):
                raise ValueError("incomplete frame trace")
            c["socket_calls"] = c["sendmsg"] + c["recvmsg"] + c["ppoll"]
        elif ("calls" in row or not 0 <= row["over_period"] <= cycles
              or len(row["ns"]) != 4 or sorted(row["ns"]) != row["ns"]
              or row["cpu_ns"] <= 0):
            raise ValueError("invalid timing probe")
        row["arm"] = arm


def differences(rows, kind):
    timings = [x for x in rows if x["format"] == kind and "ns" in x]
    per_pair = []
    if not timings or len(timings) % 2:
        raise ValueError("missing timing pair")
    for i in range(0, len(timings), 2):
        a, b = sorted(timings[i:i+2], key=lambda x: x["arm"])
        if (a["arm"], b["arm"]) != ("A", "B") or any(a[k] != b[k] for k in (
                "blocks", "frames", "policy", "priority", "warmup")):
            raise ValueError("unpaired timing result")
        delta = [y-x for x,y in zip(a["ns"],b["ns"],strict=True)]
        per_pair.append(dict(zip(("p50", "p99", "p999", "max"), delta, strict=True),
                             cpu_ns_per_block=(b["cpu_ns"]-a["cpu_ns"])/a["blocks"],
                             over_period=b["over_period"]-a["over_period"]))
    return dict(pairs=per_pair, median={k: statistics.median(p[k] for p in per_pair) for k in per_pair[0]})


def run(opt):
    plan = list(schedule(opt.block, opt.pairs, opt.cycles))
    hosts = {"A": opt.gpui.resolve()/"host"}
    if opt.after:
        hosts["B"] = opt.after.resolve()/"host"
    hashes, api = identities(hosts)
    with tempfile.TemporaryDirectory() as work:
        probe = Path(work)/"probe"
        profile = Path(work)/"private"
        (profile/"run").mkdir(mode=0o700,parents=True)
        probe.mkdir()
        wrappers = build(probe, hosts["A"], bool(opt.pairs), opt.faults)
        command = benchmark.sandbox(opt, probe, profile, wrappers)
        if opt.after:
            command.extend(["--ro-bind", hosts["B"], "/candidate"])
        command.extend(["--setenv", "DAWLAB_HOST_LIVE", "1", "--chdir", "/probe",
                        "--", "bash", "-ec", benchmark.DISPLAY+SCRIPT, "process"])
        command.extend(str(arg) for run in plan for arg in run)
        result = paired.timed_run(command, 180, opt.stop_file)
        if result.returncode:
            raise RuntimeError(result.stderr[-1600:])
        rows = [json.loads(line[8:]) for line in result.stdout.splitlines() if line.startswith("PROCESS ")]
        validate(plan, rows)
        if opt.faults and any(r["faults_transient_skips"] < 2 for r in rows):
            raise ValueError("missing transient bypass")
        report = dict(schema=1, mode="unpaced", rate=48000, files=hashes, api=api, rows=rows,
                      fault_injection=opt.faults,
                      fixtures={p.name: paired.digest(p) for p in (
                          probe/"v2/ClickProbe.dll", probe/"v3/ClickProbe3.vst3")})
        if opt.pairs:
            report["B_minus_A"] = {kind: differences(rows, kind) for kind in FORMATS}
        return report


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--before", dest="gpui", type=Path, required=True, help="GPUI directory (A)")
    parser.add_argument("--after", type=Path, help="GPUI directory (B), requires --pairs")
    parser.add_argument("--wine", type=Path, required=True, help="verified Wine runtime")
    parser.add_argument("--xbin", type=Path, default=Path("/usr/bin"))
    parser.add_argument("--block", type=int, default=128, choices=(64,128,256,512,1024))
    parser.add_argument("--cycles", type=int, default=20000)
    parser.add_argument("--pairs", type=int, choices=range(1,11), default=0)
    parser.add_argument("--stop-file", type=Path)
    parser.add_argument("--faults", action="store_true", help="stall, recover, then exit synthetic DLL")
    parser.set_defaults(compare=False, rtkit=False, normal=True)
    args = parser.parse_args()
    if args.faults and args.after:
        parser.error("--faults runs one client without timing")
    if bool(args.pairs) != bool(args.after) or not 1000 <= args.cycles <= 1000000:
        parser.error("--after requires --pairs and vice versa, --cycles must be in 1000..1000000")
    print(json.dumps(run(args), indent=2))
