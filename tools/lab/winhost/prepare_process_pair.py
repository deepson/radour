#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Build a reference and the discarded poll-first variant outside the source tree."""
import argparse
from pathlib import Path
import shutil
import subprocess as sp
import sys
import tempfile

from process_pair import HERE, COMMON, CLIENTS, identities


def prepare(sources, output):
    output.mkdir(mode=0o700, parents=True, exist_ok=False)
    hosts = {arm: output/arm/"host" for arm in "AB"}
    for host in hosts.values():
        host.mkdir(parents=True)
    for version in (2, 3):
        name = f"dawlab-host-vst{version}.so"
        sp.run(["g++", "-std=c++17", "-O2", "-fPIC", "-shared", "-fno-gnu-unique",
                f"-DHOST_VST{version}", HERE.parent/"engine/bridge_module.cc", "-o",
                hosts["A"]/name, "-ldl", "-pthread"], check=True)
        shutil.copy2(hosts["A"]/name, hosts["B"]/name)

    with tempfile.TemporaryDirectory(dir=output) as temp:
        private = Path(temp)
        variant = private/"tools/lab/winhost"
        shutil.copytree(HERE/"src", variant/"src")
        for file in ("build.py", "test_frame.cc", "sdk-3.7.7.diff", "inputs.py", "sources.py", "SHA256SUMS"):
            shutil.copyfile(HERE/file, variant/file)
        with (HERE/"process_wait.diff").open("rb") as patch:
            sp.run(["patch", "--batch", "--forward", "--fuzz=0", "-p1"], stdin=patch, cwd=private, check=True)
        work = private/"build"
        # build.py verifies every archive and refreshes changed source files
        # before each incremental build. Retain the A binaries before B.
        for arm, tree in (("A", HERE), ("B", variant)):
            sp.run([sys.executable, "-B", tree/"build.py", sources, work, "--jobs", "1"], check=True)
            for name in COMMON[2:]+CLIENTS:
                shutil.copy2(work/"bin"/name, hosts[arm]/name)
    hashes, _ = identities(hosts)
    if any(hashes["A"][f] == hashes["B"][f] for f in CLIENTS):
        raise ValueError("the experiment did not change both native clients")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("sources", type=Path)
    parser.add_argument("output", type=Path, help="new directory for A and B")
    args = parser.parse_args()
    prepare(args.sources.resolve(strict=True), args.output.resolve())
