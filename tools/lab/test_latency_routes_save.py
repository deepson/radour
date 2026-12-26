# SPDX-License-Identifier: GPL-3.0-or-later
"""Save and reopen a single edited audio connection during Dummy queue delivery."""
import argparse
import ast
import hashlib
from pathlib import Path
import shutil
import subprocess
import tempfile
import xml.etree.ElementTree as ET

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("tree", type=Path, help="configured source tree matching the Waf install")
parser.add_argument("--pairs", type=int, default=512,
                    help="auxiliary connect/disconnect pairs, 0 runs six controls only")
parser.add_argument("--via-auto-connect", action="store_true", help="use save_state_after_auto_connect")
args = parser.parse_args()
if not 0 <= args.pairs <= 4096:
    parser.error("use 0..4096 auxiliary pairs")

here = Path(__file__).resolve().parent
tree = args.tree.resolve(strict=True)
build = tree / "build"
cache = {}
for line in (build / "c4che/_cache.py").read_text().splitlines():
    key, _, value = line.partition(" = ")
    if key in {"CXX", "CXXFLAGS", "DEFINES", "PREFIX", "LIBDIR"} or key.startswith("INCLUDES_"):
        cache[key] = ast.literal_eval(value)
prefix = Path(cache["PREFIX"])
lib = Path(cache["LIBDIR"]) / "ardour9"


# Waf assigns a numeric suffix per utility built from the same common.cc.
objects = sorted((build / "session_utils").glob("common.cc.*.o"))
if not objects:
    raise SystemExit("Missing session_utils/common.cc.*.o in the supplied build")
reference = [objects[0], lib / "libardour.so.3",
             lib / "backends/libdummy_audiobackend.so"]


def fingerprint():
    return {path.name: hashlib.sha256(path.read_bytes()).hexdigest() for path in reference}


includes = ["session_utils", "libs", "build/libs", "build/libs/ardour", "build/libs/pbd"]
includes.extend(str(d) for d in (tree / "libs").iterdir() if d.is_dir())
for key, paths in cache.items():
    if key.startswith("INCLUDES_"):
        includes.extend(p for p in paths if p)
flags = cache["CXX"] + cache["CXXFLAGS"] + ["-O0", "-Wno-deprecated-declarations", "-pthread"]
flags += ["-D" + d for d in cache["DEFINES"]] + ["-I" + str(tree / p) for p in dict.fromkeys(includes)]
flags += [here / "test_latency_routes_save.cc", objects[0],
          "-L" + str(lib), "-Wl,-rpath-link," + str(lib), "-lardour", "-lpbd", "-levoral", "-ltemporal", "-lmidipp"]
flags += subprocess.check_output(["pkg-config", "--libs", "glibmm-2.4", "giomm-2.4", "libxml-2.0"], text=True).split()


def build_probe(tmp):
    exe = tmp / "save-probe"
    dll = tmp / "dll"
    (dll / "backends").mkdir(parents=True)
    (dll / "backends/libdummy_audiobackend.so").symlink_to(lib / "backends/libdummy_audiobackend.so")
    (dll / "panners").symlink_to(lib / "panners")
    env = {"PATH": "/usr/bin:/bin", "LC_ALL": "C", "TZ": "UTC", "LD_LIBRARY_PATH": str(lib),
           "ARDOUR_DLL_PATH": str(dll),
           "ARDOUR_CONFIG_PATH": str(prefix / "etc/ardour9"), "ARDOUR_DATA_PATH": str(prefix / "share/ardour9"),
           "ARDOUR_NO_PATCHFILES": "1"}
    for key in ("LV2_PATH", "LADSPA_PATH", "LXVST_PATH", "VST_PATH", "VST3_PATH"):
        (tmp / key).mkdir(mode=0o700)
        env[key] = str(tmp / key)
    subprocess.run(flags + ["-o", exe], cwd=tmp, check=True)
    return exe, env


def run(name):
    wd = tmp / name
    wd.mkdir()
    env = base_env.copy()
    for key in ("HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_DATA_HOME",
                "XDG_STATE_HOME", "XDG_RUNTIME_DIR", "TMPDIR"):
        (wd / key).mkdir(mode=0o700)
        env[key] = str(wd / key)
    if name != "Demo":
        shutil.copytree(tmp / "Demo/Demo", wd / "Demo")
    proc = subprocess.run([exe, name, str(args.pairs), method], env=env, cwd=wd, timeout=20,
                          text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    if proc.returncode or "[ERROR]" in proc.stdout or "[FATAL]" in proc.stdout:
        print(proc.stdout, end="")
        print(f"{name} failed to complete the probe (exit {proc.returncode})")
        raise SystemExit(2)
    return proc.stdout


def stored(name):
    root = ET.parse(tmp / "Demo/Demo" / (name + ".ardour"))
    names = ("Probe/audio_out 1", "Master/audio_in 1")
    result = []
    for port, other in (names, names[::-1]):
        nodes = root.findall(f"./Routes/Route/IO/Port[@name='{port}']")
        if len(nodes) != 1:
            raise RuntimeError(f"Missing or duplicate {port}")
        links = [p.get("other") for p in nodes[0].findall("Connection")]
        if links not in ([], [other]):
            raise RuntimeError(f"Unexpected peers on {port}: {links}")
        result.append(bool(links))
    return result


method = "auto" if args.via_auto_connect else "direct"
labels = ("Single", "Quick", "Overlap", "Published") if args.pairs else ("Single", "Quick", "Published")
before = fingerprint()
print(f"Dummy {method}, auxiliary pairs={args.pairs}", flush=True)
print(before, flush=True)
failures = []
with tempfile.TemporaryDirectory(prefix="lab-port-save-") as directory:
    tmp = Path(directory)
    exe, base_env = build_probe(tmp)
    print(run("Demo"), end="", flush=True)
    for expected in (True, False):
        for label in labels:
            name = label + ("On" if expected else "Off")
            xml = stored(name)
            lines = [line for line in run(name).splitlines() if line.startswith(f"OPEN {name} live=")]
            if len(lines) != 1:
                raise RuntimeError(f"No reload result for {name}")
            opened = int(lines[0].split("=")[1])
            # Ardour can restore an internal connection saved at either end.
            ok = any(xml) == expected and opened == expected
            print(f"{name:14} expected={int(expected)} xml={int(xml[0])}{int(xml[1])} "
                  f"reopened={opened} {'OK' if ok else 'FAIL'}", flush=True)
            if not ok:
                failures.append(name)
if before != fingerprint():
    raise SystemExit("Native reference changed during test")
if failures:
    raise SystemExit(f"Saved graph mismatch: {failures}")
print(f"PASS {2 * len(labels)} snapshots")
