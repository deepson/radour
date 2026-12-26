# SPDX-License-Identifier: GPL-3.0-or-later
"""Exercise persisted subtitle history in a throwaway libardour Dummy session."""
import ast
import os
from pathlib import Path
import re
import subprocess
import tempfile

root = Path(__file__).resolve().parents[2]
os.chdir(root)
cache = {}
for line in Path("build/c4che/_cache.py").read_text().splitlines():
    key, _, value = line.partition(" = ")
    if key in {"CXX", "CXXFLAGS", "DEFINES"} or key.startswith("INCLUDES_"):
        cache[key] = ast.literal_eval(value)

includes = ["libs/ardour/test", "libs", "build/libs"]
for prefix in ["build/libs", "libs"]:
    for subdir in ["", "ctrl-interface"]:
        includes.extend(str(p) for p in (Path(prefix) / subdir).iterdir() if p.is_dir())
for key, paths in cache.items():
    if key.startswith("INCLUDES_"):
        includes.extend(p for p in paths if p)
# Keep Waf's NDEBUG here: it affects class layout in libardour.
args = cache["CXX"] + cache["CXXFLAGS"] + ["-O1", "-Wno-deprecated-declarations", "-pthread"]
args += ["-D" + d for d in cache["DEFINES"]] + ["-I" + p for p in dict.fromkeys(includes)]
args += ["tools/lab/test_subtitle_history.cc", "libs/ardour/test/test_ui.cc"]
if any(d.startswith("LXVST_SUPPORT") for d in cache["DEFINES"]):
    args.append("libs/ardour/test/dummy_lxvst.cc")
for lib in ["ardour", "evoral", "temporal", "pbd"]:
    args.extend(["-Lbuild/libs/" + lib, "-l" + lib])
args += subprocess.check_output(["pkg-config", "--libs", "giomm-2.4", "libxml-2.0"], text=True).split()

with tempfile.TemporaryDirectory(prefix="subtitle-history-") as work:
    # Recreate SONAME links for an uninstalled Waf build without modifying it.
    tmp = Path(work)
    for lib in Path("build/libs").rglob("lib*.so"):
        info = subprocess.check_output(["readelf", "-d", lib], text=True, env=dict(os.environ, LC_ALL="C"))
        soname = re.search(r"SONAME.*?\[([^\]]+)\]", info)
        target = tmp / (soname[1] if soname else lib.name)
        if not target.exists():
            target.symlink_to(lib.resolve())
    env = dict(os.environ, LD_LIBRARY_PATH=work, HOME=work, XDG_CONFIG_HOME=work,
               XDG_CACHE_HOME=work, XDG_DATA_HOME=work, LC_ALL="C",
               ARDOUR_DLL_PATH=str(root/"build/libs"),
               ARDOUR_CONFIG_PATH=f"{root}:{root}/build:{root}/build/gtk2_ardour",
               ARDOUR_DATA_PATH=f"{root}/share:{root}/build:{root}/build/gtk2_ardour",
               ARDOUR_BACKEND_PATH=str(root/"build/libs/backends/dummy"),
               ARDOUR_PANNER_PATH=str(root/"build/libs/panners"))
    test = tmp / "test_subtitle_history"
    subprocess.run(args + ["-o", test], check=True, env=env)
    subprocess.run([test, work], check=True, env=env, timeout=45)
