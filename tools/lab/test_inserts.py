# SPDX-License-Identifier: GPL-3.0-or-later
"""Exercise real LV2 inserts in a temporary Dummy session. Optional --syntax checks the GTK sources."""
import argparse
import ast
import os
from pathlib import Path
import re
import subprocess
import tempfile

root = Path(__file__).resolve().parents[2]
os.chdir(root)
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--build", type=Path, default=root / "build")
parser.add_argument("--syntax", action="store_true")
options = parser.parse_args()
build = options.build.resolve()
cache = {}
for line in (build / "c4che/_cache.py").read_text().splitlines():
    key, _, value = line.partition(" = ")
    if key in {"CXX", "CXXFLAGS", "DEFINES"} or key.startswith("INCLUDES_"):
        cache[key] = ast.literal_eval(value)

includes = ["gtk2_ardour", "libs/ardour/test", "libs", str(build / "libs")]
for prefix in [build / "libs", root / "libs"]:
    for subdir in ["", "ctrl-interface", "tk"]:
        includes.extend(str(p) for p in (Path(prefix) / subdir).iterdir() if p.is_dir())
for key, paths in cache.items():
    if key.startswith("INCLUDES_"):
        includes.extend(p for p in paths if p)
args = cache["CXX"] + cache["CXXFLAGS"] + ["-O0", "-Wno-deprecated-declarations", "-pthread"]
args += ["-D" + d for d in cache["DEFINES"]] + ["-I" + p for p in dict.fromkeys(includes)]
if options.syntax:
    flags = ["-fsyntax-only", '-DPACKAGE="dawlab"', "-DDAWLAB_VIDEO=1", "-Ilibs/vst3",
             "-Ilibs/fst", "-I" + str(build / "gtk2_ardour"), "-I" + str(build)]
    for unit in ["processor_box", "route_time_axis", "automation_time_axis", "mixer_strip", "plugin_ui"]:
        print("Checking", unit, flush=True)
        subprocess.run(args + flags + [f"gtk2_ardour/{unit}.cc"], check=True)
args += ["tools/lab/test_inserts.cc", "libs/ardour/test/test_ui.cc"]
if any(d.startswith("LXVST_SUPPORT") for d in cache["DEFINES"]):
    args.append("libs/ardour/test/dummy_lxvst.cc")
for lib in ["ardour", "evoral", "temporal", "pbd"]:
    args.extend(["-L" + str(build / "libs" / lib), "-l" + lib])
args += subprocess.check_output(["pkg-config", "--libs", "giomm-2.4", "libxml-2.0"], text=True).split()

with tempfile.TemporaryDirectory(prefix="lab-inserts-") as work:
    # Recreate SONAME links for an uninstalled Waf build without modifying it.
    tmp = Path(work)
    for lib in (build / "libs").rglob("lib*.so"):
        info = subprocess.check_output(["readelf", "-d", lib], text=True, env=dict(os.environ, LC_ALL="C"))
        soname = re.search(r"SONAME.*?\[([^\]]+)\]", info)
        target = tmp / (soname[1] if soname else lib.name)
        if not target.exists():
            target.symlink_to(lib.resolve())
    empty = str(tmp / "empty")
    Path(empty).mkdir()
    env = dict(PATH=os.environ["PATH"], LD_LIBRARY_PATH=work,
               LV2_PATH=str(build / "libs/LV2"), LADSPA_PATH=empty, VST_PATH=empty,
               VST3_PATH=empty, XDG_STATE_HOME=work, TMPDIR=work, HOME=work, XDG_CONFIG_HOME=work,
               XDG_CACHE_HOME=work, XDG_DATA_HOME=work, LC_ALL="C",
               ARDOUR_DLL_PATH=str(build/"libs"),
               ARDOUR_CONFIG_PATH=f"{root}:{build}:{build}/gtk2_ardour",
               ARDOUR_DATA_PATH=f"{root}/share:{build}:{build}/gtk2_ardour",
               ARDOUR_BACKEND_PATH=str(build/"libs/backends/dummy"),
               ARDOUR_PANNER_PATH=str(build/"libs/panners"))
    test = tmp / "test_inserts"
    subprocess.run(args + ["-o", test], check=True, env=env)
    subprocess.run([test, work], check=True, env=env, timeout=45)
