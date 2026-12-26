#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Build a pair of disposable native VST2 bridges. Neither is installed or loaded here."""
import argparse
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import re
import subprocess as sp
import sys

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE / "priority"))
import build_host as inputs
import build_bridge as native
from build_host import require, sha

PATCH = HERE / "vst2-writev.patch"
PATCH_SHA = "3644ede8d2a71e460fe63f23da8c08bb5d641a228b4a03f4c4b8b2395b72abde"
HEADER = Path("src/common/communication/common.h")
HEADER_SHA = "e4df65997060f95071e2680ba87f6d50dbb76b07935e0cb7606877143a960077"
PREPARED = "eabb55aae971855bd887364f6e93b13d27034a2758251f1e73471827153a9535"


def prepare(work, out):
    inputs.prepare(work, out)
    # Share the pinned source extraction, then undo the diagnostic-only Winelib
    # changes so neither artifact includes the priority logging experiment.
    root = out / "tree"
    diagnostic = inputs.HERE / "vst2.patch"
    inputs.check.command(root, "/usr/bin/patch", "-R", "-p1", "--batch", "--fuzz=0",
                         data=diagnostic.read_bytes())
    (root / inputs.check.HEADER).unlink()
    require(sha(root / HEADER) == HEADER_SHA and sha(PATCH) == PATCH_SHA, "unknown patch inputs")
    meson = (root / "src/plugin/meson.build").read_text()
    block = meson.split("vst2_plugin_sources = files(", 1)[1].split(")", 1)[0]
    units = [str((root / "src/plugin" / path).resolve(strict=True).relative_to(root))
             for path in re.findall(r"'([^']+\.cpp)'", block)]
    require(len(units) == len(set(units)) == 17 and "src/plugin/bridges/vst2.cpp" in units, "units")
    flags = [x for x in native.FLAGS if x not in ("-DWITH_CLAP", "-DWITH_VST3",
                                                 "-DASIO_MUTABLE_BUFFER=mutable_buffer")]
    for name in inputs.HEADERS:
        flags += ["-Iheaders/" + name + ("/asio/include" if name == "asio" else "/include")]
    plan = {"upstream": inputs.check.REV, "tree": inputs.tree_hash(root), "patch": PATCH_SHA,
            "compiler": "/usr/bin/g++", "flags": flags, "link": native.LINK, "units": units}
    inputs.dump(out / "pair.json", plan)
    digest = sha(out / "pair.json")
    require(digest == PREPARED, "unknown plan " + digest)
    return plan


def build(out, jobs):
    import json
    require(sha(out / "pair.json") == PREPARED and sha(out / "inputs.json") == inputs.INPUT_SHA,
            "check inputs")
    plan = json.loads((out / "pair.json").read_bytes())
    root = out / "tree"
    require(sha(PATCH) == plan["patch"] and inputs.tree_hash(root) == plan["tree"], "changed sources")
    env = inputs.environment(root)
    def command(args):
        return sp.check_output(args, cwd=root, env=env, stdin=sp.DEVNULL, timeout=150).decode()
    def compile_one(i):
        src = plan["units"][i]
        print(src, flush=True)
        command([plan["compiler"], *plan["flags"], "-c", src, "-o", objects[i]])

    objects = [f"unit-{i:02d}.o" for i in range(len(plan["units"]))]
    report = {}
    for label in ("control", "writev"):
        if label == "writev":
            inputs.check.command(root, "/usr/bin/patch", "--batch", "-p1", "--fuzz=0",
                                 data=PATCH.read_bytes())
            text = (root / HEADER).read_text()
            require(text.count("asio::write(socket, parts)") == 1, "wrong patch")
        # Recompile all units, avoiding assumptions about transitive header dependencies.
        with ThreadPoolExecutor(max_workers=jobs) as pool:
            list(pool.map(compile_one, range(len(objects))))
        (out / label).mkdir()
        path = out / label / native.DSO
        command([plan["compiler"], *plan["link"], *objects, "-ldl", "-lrt", "-ldbus-1", "-o", str(path)])
        report[label] = native.abi(path, command)
        require(inputs.VERSION.encode() in path.read_bytes(), "missing version")
        print(label, report[label]["sha256"], flush=True)
    require(report["control"]["sha256"] != report["writev"]["sha256"], "no change")
    for field in ("exports", "needed", "versions"):
        require(report["control"][field] == report["writev"][field], "changed ABI " + field)
    inputs.dump(out / "abi.json", report)


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    cli.add_argument("--out", type=Path, required=True)
    cli.add_argument("--work", type=Path, help="Prepare pinned inputs from this folder")
    cli.add_argument("--jobs", type=int, choices=range(1, 7), help="Build prepared sources")
    args = cli.parse_args()
    if args.work:
        prepare(args.work.resolve(strict=True), args.out.resolve())
    if args.jobs:
        build(args.out.resolve(strict=True), args.jobs)
    if not (args.work or args.jobs):
        cli.error("--work and/or --jobs required")
