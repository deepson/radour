# SPDX-License-Identifier: GPL-3.0-or-later
"""Check queue scaling, real overlapping callbacks and stopped Dummy, then run the v1 suite."""
import argparse
import ast
import hashlib
import os
import platform
from pathlib import Path
import subprocess
import sys
import tempfile

here = Path(__file__).resolve().parent
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("tree", type=Path, help="configured source tree matching the Waf install")
parser.add_argument("--library-dir", type=Path, help="v2 build.py output, including private source copies")
mode = parser.add_mutually_exclusive_group()
mode.add_argument("--probe", choices=("stop", "parallel", "interleave"), help="only one native probe, also on v1")
mode.add_argument("--sanitize", action="store_true", help="only run queue under ASan, LSan and UBSan")
args = parser.parse_args()
tree = args.tree.resolve(strict=True)
cache = {}
for line in (tree / "build/c4che/_cache.py").read_text().splitlines():
    key, _, value = line.partition(" = ")
    if key in {"CXX", "CXXFLAGS", "DEFINES", "PREFIX", "LIBDIR"} or key.startswith("INCLUDES_"):
        cache[key] = ast.literal_eval(value)
prefix = Path(cache["PREFIX"])
lib = Path(cache["LIBDIR"]) / "ardour9"
target = args.library_dir.resolve(strict=True) if args.library_dir else lib
source = (target if args.library_dir else tree) / "libs/ardour"
library = target / "libardour.so.3"
digest = hashlib.sha256(library.read_bytes()).hexdigest()
print(library, digest, flush=True)


def native(job, mode):
    includes = [source, tree / "session_utils", tree / "libs", tree / "build/libs",
                tree / "build/libs/ardour", tree / "build/libs/pbd"]
    includes.extend(d for d in (tree / "libs").iterdir() if d.is_dir())
    for key, paths in cache.items():
        if key.startswith("INCLUDES_"):
            includes.extend(p for p in paths if p)
    common = sorted((tree / "build/session_utils").glob("common.cc.*.o"))[0]
    cxx = cache["CXX"] + cache["CXXFLAGS"] + ["-O0", "-Wno-deprecated-declarations", "-pthread"]
    cxx += ["-D" + d for d in cache["DEFINES"]] + ["-I" + str(p) for p in dict.fromkeys(includes)]
    cxx += [here / "dispatch_v2.cc", common, "-L" + str(target), "-L" + str(lib), "-Wl,-rpath-link," + str(lib),
            "-l:libardour.so.3", "-lpbd", "-levoral", "-ltemporal", "-lmidipp"]
    cxx += subprocess.check_output(["pkg-config", "--libs", "glibmm-2.4", "giomm-2.4", "libxml-2.0"],
                                   text=True).split()
    exe = job / "probe"
    subprocess.run(cxx + ["-o", exe], cwd=job, check=True)
    (job / "dll/backends").mkdir(parents=True)
    dummy = "backends/libdummy_audiobackend.so"
    (job / "dll" / dummy).symlink_to(lib / dummy)
    (job / "dll/panners").symlink_to(lib / "panners")
    env = {"PATH": "/usr/bin:/bin", "LC_ALL": "C", "TZ": "UTC", "LD_LIBRARY_PATH": f"{target}:{lib}",
           "ARDOUR_DLL_PATH": str(job / "dll"), "ARDOUR_NO_PATCHFILES": "1",
           "ARDOUR_CONFIG_PATH": str(prefix / "etc/ardour9"), "ARDOUR_DATA_PATH": str(prefix / "share/ardour9")}
    for key in ("HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_DATA_HOME", "XDG_STATE_HOME",
                "XDG_RUNTIME_DIR", "TMPDIR", "LV2_PATH", "LADSPA_PATH", "LXVST_PATH", "VST_PATH", "VST3_PATH"):
        (job / key).mkdir(mode=0o700)
        env[key] = str(job / key)
    loaded = subprocess.check_output([exe], cwd=job, env=dict(env, LD_TRACE_LOADED_OBJECTS="1"), text=True)
    if f"libardour.so.3 => {library} (" not in loaded:
        raise RuntimeError("Unexpected libardour in dispatch probe")
    result = subprocess.run([exe, mode], env=env, cwd=job, timeout=20, text=True,
                            stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    print(result.stdout, end="", flush=True)
    if (result.returncode or "[ERROR]" in result.stdout or "[FATAL]" in result.stdout
            or "PASS stopped queue empty" not in result.stdout
            or (mode != "stop" and "PASS queued(A1)" not in result.stdout)):
        raise SystemExit(2)


def queue(job):
    exe = job / "queue"
    flags = ["-O2"]
    if args.sanitize:
        flags = ["-O1", "-DSANITIZED", "-fsanitize=address,undefined", "-fno-sanitize-recover=all",
                 "-fno-omit-frame-pointer", "-fno-pie", "-no-pie"]
    subprocess.run([*cache["CXX"], "-std=c++17", *flags, "-I" + str(source), "-I" + str(tree / "libs/ardour"),
                    here / "queue_v2.cc", "-o", exe], cwd=job, check=True)
    env = dict(os.environ, ASAN_OPTIONS="detect_leaks=1") if args.sanitize else None
    subprocess.run([exe], cwd=job, env=env, timeout=20, check=True)


def symbols():
    defined = subprocess.check_output(["nm", "-CD", "--defined-only", library], text=True)
    if "ARDOUR::PortManager::connect_callback(" not in defined or any(
            key in defined for key in ("PortEventScope", "PortEvents::", "dispatch_connection(", "queued_connect_callback(")):
        raise RuntimeError("Unexpected public callback ABI")
    if args.library_dir and platform.machine() == "x86_64":
        for unit in ("port.cc", "port_manager.cc"):
            relocs = subprocess.check_output(["readelf", "-Wr", target / (unit + ".1.o")], text=True)
            slots = [line for line in relocs.splitlines() if "PortEventScope" in line]
            if not slots or any("R_X86_64_GOTTPOFF" not in line for line in slots):
                raise RuntimeError(f"Expected initial-exec TLS in {unit}")
        print("PASS initial-exec TLS in both translation units", flush=True)
    print("PASS callback symbols", flush=True)


with tempfile.TemporaryDirectory(prefix="port-save-v2-") as directory:
    tmp = Path(directory)
    if not args.probe:
        queue(tmp)
    if not args.sanitize:
        if not args.probe:
            symbols()
        native(tmp, args.probe or "interleave")
if not args.probe and not args.sanitize:
    subprocess.run([sys.executable, "-B", here / "verify.py", tree, "--library-dir", target], check=True)
if digest != hashlib.sha256(library.read_bytes()).hexdigest():
    raise RuntimeError("Library changed during test")
