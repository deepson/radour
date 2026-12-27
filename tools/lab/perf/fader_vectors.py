#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""MIX-AMP. Compare Rust to Amp::run in a Linux x86-64 Waf tree, offline.

python3 -B tools/lab/perf/fader_vectors.py --tree /path/to/ardour-tree
Build only the comparator against the existing Ardour binaries. All sessions,
profiles, and output are temporary. The helper also needs Waf session_utils,
Dummy, and the matching installed test prefix's config and data.
"""
import argparse
import ast
import hashlib
import os
import platform
from pathlib import Path
import subprocess as sp
import tempfile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
RATES = (44100, 48000, 96000, 192000)


def compile_oracle(tree, work):
    build = tree / "build"
    cache = {}
    for line in (build / "c4che/_cache.py").read_text().splitlines():
        key, _, val = line.partition(" = ")
        if key in {"CXX", "CXXFLAGS", "PREFIX", "DEFINES"} or key.startswith("INCLUDES_"):
            cache[key] = ast.literal_eval(val)
    includes = [tree / "session_utils", tree / "libs/ctrl-interface/control_protocol"]
    for folder in (tree / "libs", build / "libs", tree / "libs/tk"):
        includes.extend([folder, *sorted(p for p in folder.iterdir() if p.is_dir())])
    for key, paths in cache.items():
        if key.startswith("INCLUDES_"):
            includes.extend(paths)

    # Expose only the Dummy backend. Resolve dependencies directly to Waf files.
    lib = work / "lib"
    (lib / "backends").mkdir(parents=True)
    (lib / "panners").mkdir()
    for folder in (build / "libs", build / "libs/tk", build / "libs/ctrl-interface"):
        for so in folder.glob("*/lib*.so*"):
            if so.is_file():
                (lib / so.name).symlink_to(so)
    dummy = build / "libs/backends/dummy/libdummy_audiobackend.so"
    (lib / "backends" / dummy.name).symlink_to(dummy.resolve(strict=True))
    for so in (build / "libs/panners").glob("*/lib*.so"):
        (lib / "panners" / so.name).symlink_to(so)

    command = cache["CXX"] + cache["CXXFLAGS"] + [
        "-O1", "-fno-fast-math", "-fno-access-control", "-Wno-deprecated-declarations",
        '-DPACKAGE="libardour"', "-pthread",
    ]
    command += ["-D" + d for d in cache["DEFINES"]]
    command += ["-I" + str(p) for p in dict.fromkeys(includes) if p]
    command += [HERE / "fader_vectors.cc", build / "session_utils/common.cc.1.o",
                "-L" + str(lib), "-Wl,-rpath-link," + str(lib),
                "-lardour", "-levoral", "-ltemporal", "-lmidipp", "-lpbd"]
    command += sp.check_output(
        ["pkg-config", "--libs", "giomm-2.4", "glibmm-2.4", "libxml-2.0"], text=True
    ).split()
    sp.run([*command, "-o", work / "native"], check=True, cwd=tree)
    return Path(cache["PREFIX"])


def synthetic_env(job, prefix, lib):
    env = {"PATH": "/usr/bin:/bin", "LC_ALL": "C", "TZ": "UTC",
           "LD_LIBRARY_PATH": str(lib), "ARDOUR_DLL_PATH": str(lib),
           "ARDOUR_CONFIG_PATH": str(prefix / "etc/ardour9"),
           "ARDOUR_DATA_PATH": str(prefix / "share/ardour9")}
    for key in ("HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_DATA_HOME",
                "XDG_STATE_HOME", "XDG_RUNTIME_DIR", "TMPDIR", "LV2_PATH", "VAMP_PATH",
                "LADSPA_PATH", "LXVST_PATH", "VST_PATH", "VST3_PATH"):
        path = job / key
        path.mkdir(mode=0o700)
        env[key] = str(path)
    return env


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tree", type=Path, default=ROOT)
    parser.add_argument("--native-only", action="store_true")
    parser.add_argument("--optimized", action="store_true", help="optimize only the audio test package")
    args = parser.parse_args()
    if platform.system() != "Linux" or platform.machine() != "x86_64":
        parser.error("this Waf comparator requires Linux x86-64 for its MXCSR probe")
    tree = args.tree.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="radour-fader-") as directory:
        work = Path(directory)
        prefix = compile_oracle(tree, work)
        lib = work / "lib"
        so = lib / "libardour.so"
        digest = hashlib.sha256(so.read_bytes()).hexdigest()
        print("libardour.so SHA256", digest, flush=True)
        for rate in RATES:
            job = work / str(rate)
            job.mkdir()
            (job / ".synthetic-fader").touch()
            env = synthetic_env(job, prefix, lib)
            sp.run([work / "native", str(rate)], cwd=job, env=env, check=True, timeout=60)
            size = (job / "flush.bin").stat().st_size
            if size != (job / "ieee.bin").stat().st_size or size < 1:
                raise RuntimeError("empty or incomplete fader fixture")
            print(rate, "Hz, bytes per float mode", size, flush=True)
        if hashlib.sha256(so.read_bytes()).hexdigest() != digest:
            raise RuntimeError("Waf libardour changed during the run")
        if not args.native_only:
            opt = ["--config", "profile.test.package.daw-lab-audio.opt-level=3"] if args.optimized else []
            sp.run([ROOT / "rust-daw/dev.sh", "test", "--locked", "-p", "daw-lab-audio", *opt,
                    "--test", "fader", "--", "--include-ignored", "--nocapture", "--test-threads=1"],
                   env=dict(os.environ, RADOUR_FADER_VECTORS=str(work)), cwd=ROOT, check=True)


if __name__ == "__main__":
    main()
