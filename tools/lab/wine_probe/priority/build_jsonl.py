#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Build a second, private-file-only VST2 diagnostic. Never load a target module."""
from concurrent.futures import ThreadPoolExecutor
import argparse
import json
from pathlib import Path
import shutil
import subprocess as sp
import sys
import tempfile

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import build_host as base
from check import require
import studio_runtime

SINK = HERE / "priority_jsonl.h"
HOST_SHA = "32f77304831237a07cb268afbf4103e5892ee446bb5d3c239fb0101b8c7d5276"
META_SHA = "6c1e40b343074cb86bdf4186d94b46f007f9ff3d49a21685e73a0ab90a492b58"


def stock(studio):
    files, revision = studio_runtime.verified(studio)
    require(revision == studio_runtime.DEVELOPMENT, "expected yabridge 7529c2d6")
    for key, record in files.items():
        if key.startswith("runtime/yabridge/"):
            path = studio / key
            require(path.resolve() == path and base.sha(path) == record["sha256"], f"changed stock {key}")


def inputs(source):
    require(base.sha(source / "inputs.json") == base.INPUT_SHA, "unknown build plan")
    info = json.loads((source / "inputs.json").read_text())
    require(base.tree_hash(source / "tree") == info["tree"], "modified original sources")
    require(base.inspect(source / "host")["sha256"][base.ELF] == base.HOST_SHA, "wrong stderr host")
    for tool, digest in info["tools"].items():
        require(base.sha(Path("/usr/bin", tool).resolve(strict=True)) == digest, f"tool changed {tool}")
    return info


def change(tree):
    header = tree / base.check.HEADER
    source = header.read_text()
    for old, new in (("#pragma once", '#pragma once\n#include "priority_jsonl.h"'),
                     ("const auto result = ::write(STDERR_FILENO, out.text, out.used);\n            (void)result;",
                      "report_private(out.text, out.used);")):
        require(source.count(old) == 1, "unexpected report implementation")
        source = source.replace(old, new)
    header.write_text(source)
    shutil.copyfile(SINK, header.with_name(SINK.name))


def inspect(folder):
    result = base.inspect(folder, diagnostic=False)
    require(result["sha256"][base.ELF] == HOST_SHA, "unknown JSONL host")
    data = (folder / base.ELF).read_bytes()
    require(all(s in data for s in (b"LAB_PROBE\0", b"sandbox\0", b"lab-vst2-rt.jsonl\0",
                                     b"LAB_VST2_RT ", base.VERSION.encode())), "missing private sink")
    info = base.check.command(folder, "/usr/bin/readelf", "-W", "-d", "--dyn-syms", str(folder / base.ELF))
    require("BIND_NOW" in info and all("UND " + symbol + "@" in info for symbol in
            ("openat", "sched_setscheduler", "sched_getscheduler", "sched_getparam", "__assert_fail")),
            "missing Winelib diagnostics")
    return result


def build(source, output):
    info = inputs(source)
    if not output.exists():
        output.mkdir(mode=0o700)
    require(not output.is_symlink() and output.is_dir(), "invalid build destination")
    with tempfile.TemporaryDirectory(dir=output, prefix="objects-") as directory:
        scratch = Path(directory)
        tree = scratch / "tree"
        shutil.copytree(source / "tree", tree)
        change(tree)
        tree_sha = base.tree_hash(tree)
        objects = [scratch / f"unit{i:02d}.o" for i in range(len(info["units"]))]

        def command(*args):
            sp.run([base.COMPILER, *args], cwd=tree, env=base.environment(scratch), timeout=200,
                   stdin=sp.DEVNULL, check=True)

        def compile_one(i):
            print(info["units"][i], flush=True)
            command(*info["flags"], f"-frandom-seed=unit{i}", "-c", info["units"][i], "-o", objects[i])

        with ThreadPoolExecutor(max_workers=2) as pool:
            list(pool.map(compile_one, range(len(objects))))
        results = []
        for name in ("first", "second"):
            folder = scratch / name
            folder.mkdir()
            command(*objects, *info["link"], "-o", folder / base.LAUNCHER)
            results.append(inspect(folder))
        require(results[0] == results[1], "the two links differ")
        require(inputs(source) == info, "original changed during build")
        old = base.inspect(source / "host")
        require(all(results[0][key] == old[key] for key in ("imports", "needed")), "unexpected import change")
        report = dict(results[0], parent_inputs=base.INPUT_SHA, parent_host=base.HOST_SHA,
                      sink=base.sha(SINK), tree=tree_sha)
        dest = output / "host"
        if dest.exists():
            require(inspect(dest) == results[0] and json.loads((output / "host.json").read_text()) == report,
                    "independent rebuild differs")
            print("PASS independent rebuild, same two files")
        else:
            shutil.copytree(scratch / "first", dest)
            base.dump(output / "host.json", report)
        print(json.dumps(results[0]["sha256"], indent=2))


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    cli.add_argument("--work", type=Path, required=True)
    cli.add_argument("--studio", type=Path, required=True, help="stock Studio 61 for read-only hash checks")
    cli.add_argument("--verify", action="store_true", help="check the two diagnostic builds without compiling")
    opt = cli.parse_args()
    base_dir = (opt.work / "bridge-upgrade").resolve(strict=True)
    studio = opt.studio.resolve(strict=True)
    source, output = base_dir / "priority-built-61", base_dir / "priority-built-61-jsonl"
    require(not output.resolve().is_relative_to(studio), "build outside Studio")
    stock(studio)
    if not opt.verify:
        build(source, output)
    inputs(source)
    require(base.sha(output / "host.json") == META_SHA, "unknown JSONL manifest")
    meta = json.loads((output / "host.json").read_text())
    require(meta["sink"] == base.sha(SINK) and all(meta[k] == v for k, v in inspect(output / "host").items()),
            "manifest mismatch")
    stock(studio)
    print("PASS JSONL pair, original diagnostic and all 9 stock yabridge files")
