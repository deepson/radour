# SPDX-License-Identifier: GPL-3.0-or-later
"""Test port publication on Dummy and the stock new_session utility with fresh profiles."""
import argparse
import ast
import hashlib
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import xml.etree.ElementTree as ET

here = Path(__file__).resolve().parent
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("tree", type=Path, help="matching configured Ardour tree (read only)")
parser.add_argument("--repeats", type=int, default=2, help="CLI sessions per MIDNAM setting")
parser.add_argument("--library-dir", type=Path, help="private directory containing libardour.so.3")
parser.add_argument("--relink-with", type=Path, metavar="LIBDAW_CUES_A",
                    help="recompile this checkout's port.cc into a NEW --library-dir using Waf objects")
args = parser.parse_args()
if args.repeats < 1 or (args.relink_with and not args.library_dir):
    parser.error("Use positive repeats and specify --library-dir when relinking")

tree = args.tree.resolve(strict=True)
build = tree / "build"
cache = {}
for line in (build / "c4che/_cache.py").read_text().splitlines():
    key, _, value = line.partition(" = ")
    if key in {"CXX", "CXXFLAGS", "DEFINES", "PREFIX", "LIBDIR"} or key.startswith("INCLUDES_"):
        cache[key] = ast.literal_eval(value)
prefix = Path(cache["PREFIX"])
lib = Path(cache["LIBDIR"]) / "ardour9"
cli = lib / "utils/dawlab9-new_session"
target = args.library_dir.resolve() if args.library_dir else lib
includes = [tree / "session_utils", tree / "libs", build / "libs", build / "libs/ardour", build / "libs/pbd"]
includes += [d for d in (tree / "libs").iterdir() if d.is_dir()]
for key, paths in cache.items():
    if key.startswith("INCLUDES_"):
        includes.extend(p for p in paths if p)
cxx = cache["CXX"] + cache["CXXFLAGS"] + ["-pthread", "-Wno-deprecated-declarations"]
cxx += ["-D" + d for d in cache["DEFINES"]] + ["-I" + str(p) for p in dict.fromkeys(includes)]
link = ["-L" + str(lib), "-Wl,-rpath-link," + str(lib)]


def relink():
    # Keep the Waf tree, install prefix and shared Cargo target untouched.
    cues = args.relink_with.resolve(strict=True)

    def inputs():
        paths = [build / "c4che/_cache.py", lib / "libardour.so.3", cues]
        paths.extend((build / "libs/ardour").glob("*.1.o"))
        paths.extend((build / "libs").glob("*/*.a"))
        return {p: p.stat().st_mtime_ns for p in paths}

    before = inputs()
    objects = sorted(p for p in before if p.suffix == ".o")
    i = objects.index(build / "libs/ardour/port.cc.1.o")
    target.mkdir()
    # Copy the translation unit so quoted headers resolve in the configured tree only.
    source = shutil.copyfile(here.parents[1] / "libs/ardour/port.cc", target / "port.cc")
    objects[i] = target / "port.cc.1.o"
    subprocess.run(cxx + ["-fPIC", '-DPACKAGE="ardour9"', '-DLIBARDOUR="ardour9"', "-DLIBARDOUR_DLL_EXPORTS",
                         "-c", source, "-o", objects[i]], cwd=target, check=True)
    archives = [cues]
    for folder in ("ardour", "fluidsynth", "libltc", "lua", "staffpad", "zita-resampler", "zita-convolver"):
        archives += sorted((build / "libs" / folder).glob("*.a"))
    dynamic = subprocess.check_output(["readelf", "-d", lib / "libardour.so.3"], text=True,
                                      env=dict(os.environ, LC_ALL="C"))
    deps = ["-l:" + name for name in re.findall(r"NEEDED.*?\[([^]]+)\]", dynamic)]
    subprocess.run(cache["CXX"] + ["-shared", "-pthread", "-Wl,-soname,libardour.so.3",
                   "-o", target / "libardour.so.3", *objects, "-Wl,--start-group", *archives,
                   "-Wl,--end-group", *link, *deps], cwd=target, check=True)
    if before != inputs():
        raise RuntimeError("The Waf inputs changed during relink. Repeat in a fresh directory.")


def check_session(job):
    session = ET.parse(job / "Base/Base.ardour").getroot()
    misc = ET.parse(job / "XDG_CONFIG_HOME/dawlab9/session_port.rc").getroot()
    if session.get("sample-rate") != "48000":
        raise RuntimeError("Unexpected sample rate")
    for route in ("Master", "auditioner", "Click"):
        for channel in ([1] if route == "Click" else [1, 2]):
            name = f"{route}/audio_out {channel}"
            root = session if route == "Master" else misc
            ports = root.findall(f".//Port[@name='{name}']")
            expected = [1, 2] if route == "Click" else [channel]
            peers = sorted(c.get("other") for port in ports for c in port if c.get("other"))
            if len(ports) != 1 or peers != [f"system:playback_{n}" for n in expected]:
                raise RuntimeError(f"Incorrect persisted connections for {name}: {peers}")


def run(binary, disabled):
    with tempfile.TemporaryDirectory(prefix="dummy-ports-") as directory:
        job = Path(directory)
        env = {"PATH": "/usr/bin:/bin", "LC_ALL": "C", "LANG": "C", "TZ": "UTC",
               "LD_LIBRARY_PATH": f"{target}:{lib}", "ARDOUR_DLL_PATH": str(lib),
               "VAMP_PATH": str(lib / "vamp"), "ARDOUR_CONFIG_PATH": str(prefix / "etc/ardour9"),
               "ARDOUR_DATA_PATH": str(prefix / "share/ardour9")}
        for key in ("HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_DATA_HOME", "XDG_STATE_HOME",
                    "XDG_RUNTIME_DIR", "TMPDIR", "LV2_PATH", "LADSPA_PATH", "LXVST_PATH", "VST_PATH", "VST3_PATH"):
            (job / key).mkdir(mode=0o700)
            env[key] = str(job / key)
        if disabled:
            env["ARDOUR_NO_PATCHFILES"] = "1"
        cmd = [binary]
        if binary == cli:
            cmd += ["-m", "2", "-s", "48000", job / "Base"]
        result = subprocess.run(cmd, env=env, cwd=job, text=True, timeout=30,
                                stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        print(result.stdout, end="", flush=True)
        if result.returncode or "[ERROR]" in result.stdout or "[FATAL]" in result.stdout:
            raise RuntimeError(f"{binary.name} exit={result.returncode} MIDNAM={not disabled}")
        if binary == cli:
            check_session(job)
        elif "PASS Dummy port publication" not in result.stdout:
            raise RuntimeError("Missing connection test result")


if args.relink_with:
    relink()
library = target / "libardour.so.3"
digest = hashlib.sha256(library.read_bytes()).hexdigest()
print(f"{library} sha256={digest}", flush=True)
with tempfile.TemporaryDirectory(prefix="test-ports-") as directory:
    probe = Path(directory) / "probe"
    common = sorted((build / "session_utils").glob("common.cc.*.o"))[0]
    flags = subprocess.check_output(["pkg-config", "--libs", "glibmm-2.4", "giomm-2.4", "libxml-2.0"],
                                    text=True).split()
    subprocess.run(cxx + ["-O0", here / "test_routing_ref_ports.cc", common, *link,
                   "-lardour", "-lpbd", "-levoral", "-ltemporal", "-lmidipp", *flags, "-o", probe],
                   cwd=directory, check=True)
    # Confirm that neither executable resolves libardour to a different build.
    for binary in (probe, cli):
        loaded = subprocess.check_output([binary], cwd=directory, text=True,
                                         env={"LC_ALL": "C", "LD_TRACE_LOADED_OBJECTS": "1",
                                              "LD_LIBRARY_PATH": f"{target}:{lib}"})
        if f"libardour.so.3 => {library} (" not in loaded:
            raise RuntimeError(f"{binary.name} did not resolve {library}")
    for disabled in (True, False):
        run(probe, disabled)
        for _ in range(args.repeats):
            run(cli, disabled)
        print(f"PASS MIDNAM={not disabled}: {args.repeats} CLI sessions and saved connections", flush=True)
if digest != hashlib.sha256(library.read_bytes()).hexdigest():
    raise RuntimeError("libardour changed during the test")
