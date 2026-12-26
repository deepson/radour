# SPDX-License-Identifier: GPL-3.0-or-later
"""Build a standalone libardour test against a configured Linux build, read-only."""
import argparse
import ast
import os
from pathlib import Path
import re
import subprocess
import tempfile

root = Path(__file__).resolve().parents[2]
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--build", type=Path, default=root / "build")
build = parser.parse_args().build.resolve()
libs = build / "libs"
cache = {}
for line in (build / "c4che/_cache.py").read_text().splitlines():
    key, _, value = line.partition(" = ")
    if key in {"CXX", "CXXFLAGS", "DEFINES"} or key.startswith("INCLUDES_"):
        cache[key] = ast.literal_eval(value)

includes = [root / "gtk2_ardour", root / "libs/ardour/test", root / "libs", libs]
for base in (libs, root / "libs"):
    for path in (base, base / "ctrl-interface"):
        includes.extend(p for p in path.iterdir() if p.is_dir())
for key, paths in cache.items():
    if key.startswith("INCLUDES_"):
        includes.extend(p for p in paths if p)

# NDEBUG affects class layout. The C++ test only enables asserts after all headers.
args = cache["CXX"] + cache["CXXFLAGS"] + ["-O1", "-Wno-deprecated-declarations", "-pthread"]
args += ["-D" + d for d in cache["DEFINES"]] + ["-I" + str(p) for p in dict.fromkeys(includes)]
args += [root / "tools/lab/test_dub_takes.cc", root / "libs/ardour/test/test_ui.cc"]
if any(d.startswith("LXVST_SUPPORT") for d in cache["DEFINES"]):
    args.append(root / "libs/ardour/test/dummy_lxvst.cc")
for lib in ["ardour", "evoral", "temporal", "pbd"]:
    args.extend(["-L" + str(libs / lib), "-l" + lib])
args += subprocess.check_output(["pkg-config", "--libs", "giomm-2.4", "libxml-2.0"], text=True).split()

with tempfile.TemporaryDirectory(prefix="dub-takes-") as work:
    # Supply missing SONAME links without modifying the uninstalled Waf libraries.
    tmp = Path(work)
    for lib in libs.rglob("lib*.so"):
        info = subprocess.check_output(["readelf", "-d", lib], text=True, env=dict(os.environ, LC_ALL="C"))
        soname = re.search(r"SONAME.*?\[([^\]]+)\]", info)
        target = tmp / (soname[1] if soname else lib.name)
        if not target.exists():
            target.symlink_to(lib.resolve())
    env = dict(PATH=os.environ["PATH"], LD_LIBRARY_PATH=work, HOME=work, XDG_CONFIG_HOME=work,
               XDG_CACHE_HOME=work, XDG_DATA_HOME=work, LC_ALL="C", TMPDIR=work,
               ARDOUR_NO_PATCHFILES="1", ARDOUR_DLL_PATH=str(libs),
               ARDOUR_CONFIG_PATH=f"{root}:{build}:{build}/gtk2_ardour",
               ARDOUR_DATA_PATH=f"{root}/share:{build}:{build}/gtk2_ardour",
               ARDOUR_BACKEND_PATH=str(libs / "backends/dummy"),
               ARDOUR_PANNER_PATH=str(libs / "panners"))
    test = tmp / "test_dub_takes"
    subprocess.run(args + ["-o", test], check=True, env=env, cwd=tmp)
    subprocess.run([test, work], check=True, env=env, cwd=tmp, timeout=45)
