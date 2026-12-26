# SPDX-License-Identifier: GPL-3.0-or-later
"""Verify MIDNAM shutdown and run the actual short-lived CLI in clean profiles."""
import argparse
import ast
from pathlib import Path
import subprocess
import tempfile
import xml.etree.ElementTree as ET

ROOT = Path(__file__).resolve().parents[2]


def compile_test(binary):
    cache = {}
    for line in (ROOT / "build/c4che/_cache.py").read_text().splitlines():
        key, _, value = line.partition(" = ")
        if key in ("CXX", "CXXFLAGS", "DEFINES", "PREFIX") or key.startswith("INCLUDES_"):
            cache[key] = ast.literal_eval(value)
    prefix = Path(cache["PREFIX"])
    lib = prefix / "lib/ardour9"
    flags = cache["CXX"] + cache["CXXFLAGS"] + ["-O1", "-Wno-deprecated-declarations", "-pthread"]
    flags += ["-D" + d for d in cache["DEFINES"]]
    includes = ["session_utils", "libs", "build/libs", "build/libs/ardour", "build/libs/pbd"]
    includes.extend(str(p) for p in (ROOT / "libs").iterdir() if p.is_dir())
    for key, value in cache.items():
        if key.startswith("INCLUDES_"):
            includes.extend(value)
    flags += ["-I" + p for p in dict.fromkeys(includes)]
    flags += ["tools/lab/test_midnam_shutdown.cc", "build/session_utils/common.cc.5.o",
              "-L" + str(lib), "-Wl,-rpath-link," + str(lib),
              "-lardour", "-lpbd", "-levoral", "-ltemporal", "-lmidipp"]
    flags += subprocess.check_output(["pkg-config", "--libs", "glibmm-2.4", "giomm-2.4", "libxml-2.0"],
                                     text=True).split()
    subprocess.run(flags + ["-o", binary], cwd=ROOT, check=True)
    return prefix


def run(work, prefix, args, disabled, recreate=False, cli=False, library_dir=None):
    lib = prefix / "lib/ardour9"
    with tempfile.TemporaryDirectory(dir=work) as tmp:
        job = Path(tmp)
        env = {"PATH": "/usr/bin:/bin", "LC_ALL": "C", "LANG": "C", "TZ": "UTC",
               "LD_LIBRARY_PATH": str(lib), "ARDOUR_DLL_PATH": str(lib), "VAMP_PATH": str(lib / "vamp"),
               "ARDOUR_CONFIG_PATH": str(prefix / "etc/ardour9"), "ARDOUR_DATA_PATH": str(prefix / "share/ardour9")}
        if library_dir:
            env["LD_LIBRARY_PATH"] = str(library_dir.resolve()) + ":" + str(lib)
        for key in ("HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_DATA_HOME",
                    "XDG_STATE_HOME", "XDG_RUNTIME_DIR", "TMPDIR", "LV2_PATH",
                    "LADSPA_PATH", "LXVST_PATH", "VST_PATH", "VST3_PATH"):
            directory = job / key
            directory.mkdir(mode=0o700)
            env[key] = str(directory)
        if disabled:
            env["ARDOUR_NO_PATCHFILES"] = "1"
        if recreate:
            env["TEST_RECREATE_MIDNAM"] = "1"
        if cli:
            args = [lib / "utils/dawlab9-new_session", "-m", "2", "-s", "48000", job / "Base"]
        proc = subprocess.run(args, cwd=job, env=env, text=True, capture_output=True, timeout=30)
        if proc.returncode or "[ERROR]" in proc.stdout:
            raise RuntimeError(f"{args[0]} exited with {proc.returncode}\n{proc.stdout}\n{proc.stderr}")
        if cli and ET.parse(job / "Base/Base.ardour").getroot().get("sample-rate") != "48000":
            raise ValueError("Invalid generated session")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repeats", type=int, default=5, help="independent CLI launches per mode")
    parser.add_argument("--library-dir", type=Path, help="optional directory containing an isolated libardour.so.3")
    args = parser.parse_args()
    if args.repeats < 1:
        parser.error("Use a positive repeat count")
    with tempfile.TemporaryDirectory(prefix="midnam-") as tmp:
        work = Path(tmp).resolve()
        binary = work / "midnam"
        prefix = compile_test(binary)
        for disabled in (False, True):
            for recreate in (False, True):
                run(work, prefix, [binary], disabled, recreate, library_dir=args.library_dir)
            for _ in range(args.repeats):
                run(work, prefix, [], disabled, cli=True, library_dir=args.library_dir)
            print(f"PASS MIDNAM enabled={not disabled}, teardown, recreation and {args.repeats} CLI sessions", flush=True)


if __name__ == "__main__":
    main()
