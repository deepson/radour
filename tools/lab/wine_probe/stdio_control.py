#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Compare normal yabridge stdio pipes with an explicit private tmpfs output on isolated Gain."""
import argparse
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
BASE = "5d33c39d79a6639abb6ec2f8c71bfd6b0455ed2a7d207cb535d79bf303fd27c1"
REPORT = "d25837314e651612365e08515fc8155dfe5048f29399b57453af83b2e862ee56"
OBSERVER = "5b8e1bb024dccf5e96f6dd5f232308ca613586a574210a64e0cfa4b024b7cd90"
CONFIG = {"pipes": '["Gain.so"]\n', "file": '["Gain.so"]\ndisable_pipes = "/tmp/LabGain.out"\n'}


def sha(payload):
    return hashlib.sha256(payload).hexdigest()


for filename, expected in (("breakdown.py", BASE), ("breakdown_report.py", REPORT)):
    path = HERE / filename
    if path.is_symlink() or sha(path.read_bytes()) != expected:
        raise ValueError(f"review {filename}")
spec = importlib.util.spec_from_file_location("report", HERE / "breakdown_report.py")
report = importlib.util.module_from_spec(spec)
spec.loader.exec_module(report)
probe = report.probe
runner = probe.runner
check = probe.check
VERSION = {"schema": "lab-stdio-v1", "observer": OBSERVER, "base": BASE, "source": probe.SOURCE,
           "fixture": probe.PINNED, "gain": runner.GAIN_SHA, "runtime": runner.MANIFEST_SHA,
           "xvfb": runner.XVFB_SHA, "config": {k: sha(v.encode()) for k, v in CONFIG.items()}}


def sequence(pairs):
    check(type(pairs) is int and pairs in (1, 2, 3), "invalid pair count")
    return [mode for i in range(pairs) for mode in (("pipes", "file") if i%2 == 0 else ("file", "pipes"))]


def sandbox(temp, mode):
    check(mode in CONFIG, "invalid mode")
    args = probe.sandbox(temp, "isolated")
    i = args.index("/probe/wrappers/yabridge.toml")
    check(args[i-1] == str(temp / "isolated.toml"), "unexpected config")
    args[i-1] = str(temp / f"{mode}.toml")
    at = args.index("--chdir")
    args[at:at] = ["--ro-bind", str(temp / "stdio_observer.py"), "/probe/stdio.py"]
    check(args[-3].count("/probe/breakdown.py") == 1, "unexpected observer command")
    args[-3] = args[-3].replace("/probe/breakdown.py", "/probe/stdio.py")
    return args


def validate(row):
    mode = row["mode"]
    obs = row["observation"]
    issues = probe.validate(obs, "isolated")
    check(mode in CONFIG and len(row["stdio"]) == 3, "unexpected observations")
    for item, phase in zip(row["stdio"], obs["phases"]):
        n = sum(p[-1] for p in phase["policies"] if p[:2] == ["loader", "stdio_hint"])
        check(probe.natural(item["stdio_tasks"]) == n and probe.natural(item["waiting_epoll_hint"]) <= n,
              "invalid stdio task count")
        for key in ("stderr_bytes", "redirect_bytes"):
            probe.natural(item[key])
        t = item["topology"]
        for v in t.values():
            probe.natural(v)
        check(t["streams"] == 8 and t["redirected"] + t["pipes"] <= 8 and
              t["watched_pipe_fds"] <= t["loader_pipe_fds"] and
              t["sets_also_watching_sockets"] <= t["epoll_sets_with_pipes"], "invalid topology")
        if t["missed"] or (mode == "file" and t["redirected"] != 8) or (
                mode == "pipes" and (t["pipes"] != 8 or t["loader_pipe_fds"] != 8)):
            issues.append("unconfirmed_topology")
        if (mode == "file" and n) or (mode == "pipes" and (
                n != 4 or item["waiting_epoll_hint"] != n or t["epoll_sets_with_pipes"] != 4 or
                t["watched_pipe_fds"] != 8)):
            issues.append("unconfirmed_listeners")
    for i, stage in enumerate(("warmup", "work")):
        io = row[stage + "_io"]
        for v in io.values():
            probe.natural(v)
        before, after = row["stdio"][i:i+2]
        if any(before[k] != after[k] for k in ("stderr_bytes", "redirect_bytes")):
            issues.append("log_size_changed")
        check(io["readable"] <= io["matched"] <= min(before["stdio_tasks"], after["stdio_tasks"]),
              "invalid IO count")
        if io["readable"] != io["matched"] or before["stdio_tasks"] != io["matched"] or (
                after["stdio_tasks"] != io["matched"]):
            issues.append("incomplete_stdio_tracking")
        if io["matched"] != sum(v[2] for v in obs[stage]["groups"] if v[:2] == ["loader", "stdio_hint"]):
            issues.append("unstable_stdio_group")
        for name in ("rchar", "wchar", "syscr", "syscw"):
            check(io["readable"] or io[name] == 0, "counter without tasks")
    return sorted(set(issues))


def run(studio, xvfb, out, pairs=1, execute=False):
    order = sequence(pairs)
    studio = studio.resolve(strict=True)
    check(not out.resolve().is_relative_to(studio), "choose output outside Studio")
    out.mkdir(mode=0o700)
    out = out.resolve(strict=True)
    with tempfile.TemporaryDirectory(dir=out, prefix="stage-") as name:
        temp = Path(name)
        runner.stage(xvfb, temp / "Xvfb", runner.XVFB_SHA, 0o755)
        runner.stage(HERE / "stdio_observer.py", temp / "stdio_observer.py", OBSERVER)
        check(runner.runtime(studio, temp) == 1808, "wrong runtime")
        build, idx = runner.controls(temp, 128)
        check(idx["sha256"]["ProbeNative.so"] == probe.PINNED["ProbeNative.so"], "wrong native fixture")
        env = build.environment(temp)
        probe.compile_hosts(temp, env)
        raw = subprocess.check_output([temp / "probe/native"], cwd=temp / "probe", env=env,
                                      input=b"!!!", timeout=15)
        check(raw.startswith(b"LWD"), "native barrier sequence")
        control = probe.envelope(raw[3:])
        report.audio(control)
        (temp / "passwd").write_text(f"probe:x:{os.getuid()}:{os.getgid()}:Probe:/profile:/bin/false\n")
        (temp / "group").write_text(f"probe:x:{os.getgid()}:\n")
        for mode, config in CONFIG.items():
            (temp / f"{mode}.toml").write_text(config)
            sandbox(temp, mode)
        result = {"version": VERSION, "executed": False, "pairs": pairs, "runs": [], "control": control}
        if execute:
            for index, mode in enumerate(order, 1):
                print(f"{index}/{len(order)} {mode}", file=sys.stderr, flush=True)
                name = out / f"{index:02d}-{mode}.log"
                with name.open("xb") as err:
                    proc = subprocess.run(sandbox(temp, mode), timeout=150, cwd=temp,
                                          env={"PATH": "/usr/bin:/bin", "LC_ALL": "C"},
                                          stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=err, check=True)
                buf = proc.stdout
                check(probe.LENGTH < len(buf) < probe.LENGTH + 1024**2, "invalid output")
                log = report.read(name)
                row = json.loads(buf[probe.LENGTH:], object_pairs_hook=report.unique)
                row.update(mode=mode, **probe.envelope(buf[:probe.LENGTH]), log_sha256=sha(log),
                           hosting=runner.verify_mode(log.decode(errors="replace"), "isolated"))
                row["issues"] = validate(row)
                result["runs"].append(row)
                name.with_suffix(".json").write_text(json.dumps(row)+"\n")
            result["executed"] = True
        (out / "report.json").write_text(json.dumps(result)+"\n")
        return result


def analyze(out):
    data = json.loads(report.read(out / "report.json"), object_pairs_hook=report.unique)
    check(data["executed"] is True and data["version"] == VERSION, "missing or unknown measurement")
    report.audio(data["control"])
    rows = data["runs"]
    check([r["mode"] for r in rows] == sequence(data["pairs"]), "unexpected test order")
    for i, row in enumerate(rows, 1):
        name = out / f"{i:02d}-{row['mode']}.log"
        check(row == json.loads(report.read(name.with_suffix(".json")), object_pairs_hook=report.unique),
              "measurement mismatch")
        log = report.read(name)
        check(sha(log) == row["log_sha256"] and row["hosting"] == runner.verify_mode(
            log.decode(errors="replace"), "isolated"), "invalid host log")
        report.audio(row)
        check(row["issues"] == validate(row), "invalid observation flags")
    return rows


def summary(rows):
    for row in rows:
        start, end = row["stdio"][1:]
        matched = {key: [{"tasks": n, "covered": coverage, "cpu_ns": run, "wait_ns": wait, "slices": slices}
                         for role, name, n, _, _, coverage, run, wait, slices in row["observation"][key]["groups"]
                         if (role, name) == ("loader", "stdio_hint")] for key in ("warmup", "work")}
        print(json.dumps({"mode": row["mode"], "chain_ns": row["chain_ns"], "before": start,
                          "warmup_io": row["warmup_io"], "work_io": row["work_io"], "stdio_sched": matched,
                          "log_growth": {k: end[k]-start[k] for k in ("stderr_bytes", "redirect_bytes")},
                          "issues": row["issues"]}))


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    for param in ("studio", "xvfb", "out", "report"):
        cli.add_argument("--"+param, type=Path)
    cli.add_argument("--pairs", type=int, choices=(1, 2, 3))
    cli.add_argument("--execute", action="store_true")
    args = cli.parse_args()
    try:
        if args.report:
            check(not any((args.studio, args.xvfb, args.out, args.pairs, args.execute)), "use --report alone")
            summary(analyze(args.report))
        else:
            check(all((args.studio, args.xvfb, args.out)), "need --studio, --xvfb and --out")
            run(args.studio, args.xvfb, args.out, args.pairs or 1, args.execute)
            if args.execute:
                summary(analyze(args.out))
            else:
                print("Verified native control and fixed fixtures. No Wine runs requested.")
    except (OSError, ValueError, TypeError, KeyError, IndexError, subprocess.SubprocessError) as error:
        sys.exit(f"control failed ({type(error).__name__})")
