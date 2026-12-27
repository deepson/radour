#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Build a short-lived real Evoral oracle and run the Rust vector comparator."""
import argparse
import ast
import os
from pathlib import Path
import re
import struct
import subprocess as sp
import tempfile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]


def compile_oracle(root, work):
    build = root / "build"
    cache = {}
    for line in (build / "c4che/_cache.py").read_text().splitlines():
        key, _, val = line.partition(" = ")
        if key in {"CXX", "CXXFLAGS", "DEFINES"} or key.startswith("INCLUDES_"):
            cache[key] = ast.literal_eval(val)
    includes = [
        p for base in (root / "libs", build / "libs")
        for p in (base, *base.iterdir()) if p.is_dir()
    ]
    for key, paths in cache.items():
        if key.startswith("INCLUDES_"):
            includes.extend(paths)
    out = work / "evoral-oracle"
    cmd = cache["CXX"] + cache["CXXFLAGS"] + ["-O2", "-fno-fast-math", "-pthread"]
    cmd += ["-D" + d for d in cache["DEFINES"]]
    cmd += ["-I" + str(p) for p in dict.fromkeys(includes)]
    cmd += [HERE / "automation_vectors.cc", "-o", out]
    for name in ("evoral", "temporal", "pbd"):
        so = build / "libs" / name / f"lib{name}.so"
        cmd.append(so)
        dynamic = sp.check_output(["readelf", "-d", so], text=True)
        match = re.search(r"\(SONAME\).*?\[(lib" + name + r"\.so[.0-9]*)\]", dynamic)
        if not match:
            raise RuntimeError(f"No matching SONAME in {so}")
        (work / match[1]).symlink_to(so)
    cmd += sp.check_output(
        ["pkg-config", "--libs", "giomm-2.4", "libxml-2.0"], text=True
    ).split()
    sp.run(cmd, check=True)
    return out


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tree", type=Path, default=ROOT)
    parser.add_argument("--compile-only", action="store_true")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="radour-automation-") as work:
        out = compile_oracle(args.tree.resolve(strict=True), Path(work))
        env = dict(os.environ, LD_LIBRARY_PATH=work, RADOUR_EVORAL_ORACLE=str(out))
        smoke = sp.check_output([out], input=b"linear 2 1 0 0 8 1 0 8 3\n", env=env)
        if struct.unpack("=3f", smoke) != (0., 0.5, 1.):
            raise RuntimeError("Unexpected linear test vector")
        if not args.compile_only:
            sp.run(
                [ROOT / "rust-daw/dev.sh", "test", "--locked", "--release", "-p",
                 "daw-lab-audio", "--test", "automation_vectors", "--",
                 "--ignored", "--nocapture"],
                cwd=ROOT, env=env, check=True
            )


if __name__ == "__main__":
    main()
