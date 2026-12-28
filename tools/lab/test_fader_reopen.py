#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Run the fader/history acceptance test against a real Linux libardour with Dummy."""
import argparse
import ast
import hashlib
import os
from pathlib import Path
import re
import subprocess
import tempfile
import xml.etree.ElementTree as ET


def compile_probe(build, work, ref):
    cache = {}
    for line in (build / "c4che/_cache.py").read_text().splitlines():
        key, _, value = line.partition(" = ")
        if key in {"CXX", "CXXFLAGS", "DEFINES"} or key.startswith("INCLUDES_"):
            cache[key] = ast.literal_eval(value)

    # In a testing worktree use just the two headers from the candidate.
    # No replacement factory: Session::restore_history must use libardour.so.
    if ref:
        revision = subprocess.check_output(
            ["git", "rev-parse", "--verify", "--end-of-options", ref + "^{commit}"], text=True).strip()
        print("headers", revision, flush=True)
        for src, dst in (("gtk2_ardour/dub_gain.h", "dub_gain.h"),
                         ("libs/ardour/ardour/dub_gain_undo.h", "ardour/dub_gain_undo.h")):
            path = work / dst
            path.parent.mkdir(exist_ok=True)
            path.write_bytes(subprocess.check_output(["git", "show", revision + ":" + src]))

    includes = [work, "libs/ardour", "libs/ardour/test", "libs", build / "libs"]
    for parent in (build / "libs", Path("libs")):
        for folder in (parent, parent / "ctrl-interface"):
            includes.extend(sorted(p for p in folder.iterdir() if p.is_dir()))
    for key, paths in cache.items():
        if key.startswith("INCLUDES_"):
            includes.extend(p for p in paths if p)
    # NDEBUG affects layout. Checks in the probe do not use assert().
    args = cache["CXX"] + cache["CXXFLAGS"] + ["-O1", "-Wno-deprecated-declarations", "-pthread"]
    args += ["-D" + d for d in cache["DEFINES"]] + ["-I" + str(p) for p in dict.fromkeys(includes)]
    args += [Path(__file__).with_suffix(".cc"), "libs/ardour/test/test_ui.cc"]
    if any(d.startswith("LXVST_SUPPORT") for d in cache["DEFINES"]):
        args.append("libs/ardour/test/dummy_lxvst.cc")
    for lib in ("ardour", "evoral", "temporal", "pbd"):
        args += ["-L" + str(build / "libs" / lib), "-l" + lib]
    args += subprocess.check_output(["pkg-config", "--libs", "giomm-2.4", "libxml-2.0"], text=True).split()
    binary = work / "probe"
    subprocess.run(args + ["-Wl,-rpath-link," + str(work), "-o", binary], check=True, env=dict(os.environ, TMPDIR=str(work)))
    return binary


def runtime(build, work):
    # Recreate SONAME links only inside the private temporary directory.
    libs = build / "libs"
    for path in libs.rglob("lib*.so"):
        info = subprocess.check_output(["readelf", "-d", path], text=True, env=dict(os.environ, LC_ALL="C"))
        soname = re.search(r"SONAME.*?\[([^\]]+)\]", info)
        target = work / (soname[1] if soname else path.name)
        if not target.exists():
            target.symlink_to(path.resolve())
    root = Path.cwd()
    return dict(PATH=os.environ["PATH"], LC_ALL="C", LD_LIBRARY_PATH=str(work),
                ARDOUR_DLL_PATH=str(libs), ARDOUR_BACKEND_PATH=str(libs / "backends/dummy"),
                ARDOUR_PANNER_PATH=str(libs / "panners"), ARDOUR_NO_PATCHFILES="1",
                ARDOUR_CONFIG_PATH=f"{root}:{build}:{build}/libs/ardour",
                ARDOUR_DATA_PATH=f"{root}/share:{build}:{build}/libs/ardour")


def inspect_history(folder, phase):
    history = ET.parse(folder / "Fader.history").getroot()
    labels = ["Boost", "Region scale", "Cut", "Mute"]
    if phase == "branch":
        labels = ["Boost", "Region scale", "Branch mute"]
    if phase in ("verify", "manual"):
        labels = ["Region scale"]
    actual = [tx.get("name") for tx in history]
    if actual != labels:
        raise ValueError(f"saved transactions {actual}, expected {labels}")
    commands = history.findall(".//*[@type-name='ARDOUR::DubGainUndo']")
    if phase in ("verify", "manual"):
        if commands:
            raise ValueError("unexpected manual-gain command after branching from Manual")
        return
    if len(commands) != 1 or commands[0] not in list(history[0]):
        raise ValueError("expected just one manual-gain command in Boost")
    manual = commands[0].find("ManualGain")
    if manual is None or not abs(float(manual.attrib["value"]) - .37654321) <= 1e-12:
        raise ValueError("manual scalar missing from history")
    route = ET.parse(folder / "Fader.ardour").find("Routes/Route[@name='Voice']")
    if route is None or commands[0].get("obj-id") != route.get("id"):
        raise ValueError("manual command associated with the wrong route")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--ref", help="take candidate headers from this local Git ref")
    parser.add_argument("--strict-blocks", action="store_true", help="also require exact half-open block timing")
    args = parser.parse_args()
    os.chdir(Path(__file__).resolve().parents[2])
    build = Path(os.environ.get("DAWLAB_BUILD", "build")).resolve()
    library = build / "libs/ardour/libardour.so"
    digest = hashlib.sha256(library.read_bytes()).hexdigest()
    print("libardour SHA256", digest, flush=True)
    with tempfile.TemporaryDirectory(prefix="fader-reopen-") as directory:
        work = Path(directory)
        env = runtime(build, work)
        binary = compile_probe(build, work, args.ref)
        mismatch = False
        for rate in ("44100", "48000", "96000"):
            folder = work / rate
            for phase in ("write", "replay", "branch", "verify", "manual"):
                profile = work / (rate + "-" + phase)
                profile.mkdir(mode=0o700)
                isolated = dict(env, **{k: str(profile) for k in (
                    "HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_DATA_HOME", "XDG_RUNTIME_DIR", "TMPDIR")})
                proc = subprocess.run([binary, folder, rate, phase], env=isolated, cwd=profile, timeout=30)
                if proc.returncode == 42:
                    mismatch = True
                else:
                    proc.check_returncode()
                inspect_history(folder, phase)
        if hashlib.sha256(library.read_bytes()).hexdigest() != digest:
            raise RuntimeError("libardour changed during the test, repeat on a stable build")
        if mismatch:
            print("DIFF: block buffer vs half-open sample reference, see measurements above", flush=True)
            if args.strict_blocks:
                raise SystemExit(2)


if __name__ == "__main__":
    main()
