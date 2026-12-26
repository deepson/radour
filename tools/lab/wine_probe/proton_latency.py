#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Compare Wine loaders on a fixed offline Win64 workload, without Steam or the Proton launcher."""
import argparse
import hashlib
from pathlib import Path
import re
import subprocess as sp
import sys
import tempfile

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import current_probe as current
sys.path.insert(0, str(HERE.parent / "distribution/proton_probe"))
import probe as distribution

require, series, runner = current.require, current.series, current.runner
EXPERIMENTAL = "1795610945 experimental-11.0-20261123b-x86_64"
FINGERPRINT = "dc5254508001e996888ad96dc6df34465adf214635b7fda198cca03e759dbc1f"
SUBDIRS = ("lib/wine/x86_64-unix", "lib/wine/x86_64-windows", "lib/wine/i386-windows",
           "share/wine/fonts", "share/wine/nls", "share/wine/winmd")
WINE = {"studio": "11.22 (Staging)", "experimental": "11.0"}
ORDER = ("studio", "experimental", "experimental", "studio")


def stage_wine(script, dest):
    version, fixed, _ = distribution.read_distribution(script)
    require(version == EXPERIMENTAL, "expected the pinned Experimental build")
    origin = script.parent / "files"
    files = ["bin/wine", "bin/wineserver", "share/wine/wine.inf"]
    for folder in SUBDIRS:
        files.extend(p.relative_to(origin).as_posix()
                     for p in distribution.physical(origin / folder).iterdir())
    require(len(files) == 1813, "unexpected size of Wine tree")
    inventory = {}
    for rel in sorted(files):
        raw = distribution.read(origin / rel, fixed["files"].get("files/" + rel),
                                limit=96 * 1024**2)
        inventory[rel] = hashlib.sha256(raw).hexdigest()
        if dest:
            target = dest / rel
            target.parent.mkdir(parents=True, exist_ok=True)
            with target.open("xb") as file:
                file.write(raw)
            target.chmod(0o555 if rel.startswith(("bin/", "lib/wine/x86_64-unix/")) else 0o444)
    digest = hashlib.sha256(current.encode(inventory)).hexdigest()
    require(digest == FINGERPRINT, "unreviewed Wine inventory " + digest)
    return digest


def command(temp, label, mode, block, cycles):
    args = runner.sandbox(temp, mode, block, cycles, thread_snapshot=True)
    require("--unshare-all" in args and "--clearenv" in args and "--bind" not in args, "sandbox")
    if label == "experimental":
        index = args.index(str(temp / "runtime/wine"))
        require(args[index-1] == "--ro-bind" and args[index+1] == "/runtime/wine", "Wine mount")
        args[index] = str(temp / "experimental")
        index = args.index("--")
        args[index:index] = ["--setenv", "WINEDLLPATH", "/runtime/wine/lib/wine"]
        # Direct Wine normally inherits an existing Proton prefix. Seed only
        # Win32 modules in the disposable tmpfs, never Steam or a user's pfx.
        boot = runner.BOOT.replace("/runtime/wine/bin/wine wineboot.exe", r"""
mkdir -p /profile/wine/drive_c/windows/{system32,syswow64} /profile/wine/dosdevices
ln -s ../drive_c /profile/wine/dosdevices/c:
ln -s / /profile/wine/dosdevices/z:
ln -s /runtime/wine/lib/wine/x86_64-windows/* /profile/wine/drive_c/windows/system32/
ln -s /runtime/wine/lib/wine/i386-windows/* /profile/wine/drive_c/windows/syswow64/
/runtime/wine/bin/wine 'C:\windows\system32\wineboot.exe'""")
        args[args.index(runner.BOOT)] = boot
    else:
        require(label == "studio", "unknown loader")
    return args


def sequence(smoke):
    if smoke:
        return [(128, "isolated", "experimental")]
    return [(block, mode, label) for block in (64, 128, 256)
            for mode in ("isolated", "shared") for label in ORDER]


def inspect(out, smoke, index, block, mode, label):
    path = out / f"{index:02d}-{block}-{mode}-{label}"
    cycles = 512 if smoke else 4096
    raw = series.read(path.with_suffix(".json"))
    log = series.read(path.with_suffix(".log"))
    text = log.decode(errors="replace")
    record = series.decode(raw)
    audio = series.audio(record, block, cycles)
    host = series.log_checks(text, mode, True, True)
    require(series.snapshot_complete(host), "host snapshot incomplete")
    require(re.findall(r"wine version: +'([^'\n]*)'", text) == [WINE[label]] * 8, "wrong Wine")
    require(re.findall(r"Initializing yabridge version (\S+)", text) == [current.VERSION] * 8,
            "wrong bridge")
    require(set(re.findall(r"Initializing yabridge host version (\S+)", text)) == {current.VERSION},
            "wrong host")
    return {"index": index, "wine": WINE[label], "loader": label, "block": block, "cycles": cycles,
            "mode": mode, "log_sha256": hashlib.sha256(log).hexdigest(),
            "raw_sha256": hashlib.sha256(raw).hexdigest(),
            "wake_ns": series.ordered_stats(record["wake"], cycles), **audio, **host}


def validate(out, smoke):
    runs = [inspect(out, smoke, i, *s) for i, s in enumerate(sequence(smoke))]
    require(len({x["log_sha256"] for x in runs}) == len(runs), "repeated log")
    return {"schema": 1, "smoke": smoke, "rate": 48000, "instances": 4, "gui": False,
            "xvfb_sha256": runner.XVFB_SHA, "studio_runtime_sha256": current.MANIFEST,
            "experimental_files_sha256": FINGERPRINT, "plugin_sha256": runner.GAIN_SHA,
            "bridge": current.VERSION, "stock": current.STOCK,
            "proton_launcher": False, "hardware_xruns": None, "auto_grouping_allowed": False,
            "runs": runs}


def run(studio, xvfb, proton, out, smoke, execute):
    out = distribution.physical(out.parent, work=True) / out.name
    require(not any(out.is_relative_to(p) for p in (studio, proton.parent)), "private workdir required")
    out.mkdir(mode=0o700)
    with tempfile.TemporaryDirectory(dir=out, prefix="stage-") as work:
        temp = Path(work)
        build, _ = current.stage(studio, xvfb, temp)
        stage_wine(proton, temp / "experimental")
        cycles = 512 if smoke else 4096
        for i, (block, mode, label) in enumerate(sequence(smoke)):
            args = command(temp, label, mode, block, cycles)
            stem = out / f"{i:02d}-{block}-{mode}-{label}"
            if not execute:
                continue
            print(stem.name, flush=True)
            with stem.with_suffix(".log").open("xb") as log, stem.with_suffix(".json").open("xb") as data:
                proc = sp.run(args, cwd=temp, env={"PATH": "/usr/bin:/bin", "LC_ALL": "C"},
                              stdin=sp.DEVNULL, stdout=data, stderr=log, timeout=runner.TIMEOUT)
            require(proc.returncode == 0, "private host failed: " + str(proc.returncode))
            build.verify(series.decode(series.read(stem.with_suffix(".json"))), (48000, block, 4, cycles))
            row = inspect(out, smoke, i, block, mode, label)
            print(row["finish_ns"]["p999"], row["deadline_misses"], flush=True)
        if execute:
            (out / "report.json").write_bytes(current.encode(validate(out, smoke)))


def verify(out):
    original = series.read(out / "report.json")
    smoke = series.decode(original)["smoke"]
    require(type(smoke) is bool, "boolean expected")
    result = validate(out, smoke)
    require(current.encode(result) == original, "report mismatch")
    print("verified", len(result["runs"]), "runs,", sum(r["cycles"] for r in result["runs"]), "blocks")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    for name in ("studio", "xvfb", "proton", "out", "verify"):
        cli.add_argument("--" + name, type=Path)
    cli.add_argument("--smoke", action="store_true")
    cli.add_argument("--execute", action="store_true")
    args = cli.parse_args()
    inputs = (args.studio, args.xvfb, args.proton, args.out)
    if args.verify and not any(inputs) and not args.execute and not args.smoke:
        verify(args.verify)
    elif not args.verify and all(inputs):
        run(*inputs, args.smoke, args.execute)
        if args.execute:
            verify(args.out)
        else:
            print("dry staging verified, no Wine execution")
    else:
        cli.error("--verify DIR or --studio DIR --xvfb FILE --proton SCRIPT --out NEW_DIR [--smoke] [--execute]")
