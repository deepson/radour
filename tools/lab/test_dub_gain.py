# SPDX-License-Identifier: GPL-3.0-or-later
"""Run the real libardour gain/undo test. From the fork: python3 tools/lab/test_dub_gain.py"""
import ast
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
from xml.etree import ElementTree as ET

root = Path(__file__).resolve().parents[2]
os.chdir(root)
build = Path(os.environ.get("DAWLAB_BUILD", root / "build")).resolve()
cache = {}
for line in (build / "c4che/_cache.py").read_text().splitlines():
    key, _, value = line.partition(" = ")
    if key in {"CXX", "CXXFLAGS", "DEFINES", "WINDOWS_KEY", "LIB_LABVIDEO", "LXVST_SUPPORT"} or key.startswith("INCLUDES_"):
        cache[key] = ast.literal_eval(value)

includes = ["gtk2_ardour", "libs/ardour/test", "libs", str(build / "libs")]
for prefix in [str(build / "libs"), "libs"]:
    for subdir in ["", "ctrl-interface"]:
        includes.extend(str(p) for p in (Path(prefix) / subdir).iterdir() if p.is_dir())
for key, paths in cache.items():
    if key.startswith("INCLUDES_"):
        includes.extend(p for p in paths if p)
args = cache["CXX"] + cache["CXXFLAGS"] + ["-O1", "-Wno-deprecated-declarations", "-pthread"]
args += ["-D" + d for d in cache["DEFINES"]] + ["-I" + p for p in dict.fromkeys(includes)]


def check_editor(flags):
    # Compile the changed translation units sequentially without Waf or a display.
    ui = flags + ['-DPACKAGE="gtk2_ardour9"', "-Ilibs/vst3", "-Ilibs/fst",
                  "-I" + str(build / "gtk2_ardour"), "-Ilibs/tk/ydk/x11"]
    if cache.get("LIB_LABVIDEO"):
        ui.append("-DDAWLAB_VIDEO=1")
    if cache.get("LXVST_SUPPORT"):
        ui.append("-DLXVST_SUPPORT")
    for path in (Path("libs/tk"), build / "libs/tk"):
        ui.extend("-I" + str(p) for p in path.iterdir() if p.is_dir())
    for name in ("editor_dub_gain", "editor_actions"):
        subprocess.run(ui + ["-fsyntax-only", f"gtk2_ardour/{name}.cc"], check=True)

    menus = ET.fromstring(subprocess.check_output(
        ["cpp", "-E", "-P", "-DNDEBUG"], input=Path("gtk2_ardour/ardour.menus.in").read_bytes()))
    keys = ET.fromstring(subprocess.check_output([
        sys.executable, "-B", "tools/fmt-bindings.py", "--platform=linux",
        "--winkey=" + cache["WINDOWS_KEY"], "--accelmap", "1", root / "gtk2_ardour/ardour.keys.in"]))
    for action, key in (("dub-gain", "g"), ("dub-gain-up", "equal"), ("dub-gain-down", "minus")):
        for menu in ("DubMenu", "RegionMenuGain"):
            assert menus.find(f".//menu[@action='{menu}']/menuitem[@action='{action}']") is not None
        bindings = keys.findall(f".//Binding[@key='Primary-Secondary-{key}']")
        assert [b.get("action") for b in bindings] == ["Editor/" + action]
    print("PASS  editor syntax, menus and key bindings", flush=True)


if os.environ.get("DAWLAB_CHECK_EDITOR") == "1":
    check_editor(args)


args += ["tools/lab/test_dub_gain.cc", "libs/ardour/test/test_ui.cc"]
# In a separate worktree the read-only library may predate the new
# memento factory entry. Link the local registration into this test only.
if os.environ.get("DAWLAB_LOCAL_FACTORY") == "1":
    args += ['-DPACKAGE="libardour"', "libs/ardour/session_command.cc"]
if any(d.startswith("LXVST_SUPPORT") for d in cache["DEFINES"]):
    args.append("libs/ardour/test/dummy_lxvst.cc")
for lib in ["ardour", "evoral", "temporal", "pbd"]:
    args.extend(["-L" + str(build / "libs" / lib), "-l" + lib])
args += subprocess.check_output(["pkg-config", "--libs", "giomm-2.4", "libxml-2.0"], text=True).split()

with tempfile.TemporaryDirectory(prefix="dub-gain-") as work:
    # Recreate SONAME links for an uninstalled Waf build without modifying it.
    tmp = Path(work)
    for lib in (build / "libs").rglob("lib*.so"):
        info = subprocess.check_output(["readelf", "-d", lib], text=True, env=dict(os.environ, LC_ALL="C"))
        soname = re.search(r"SONAME.*?\[([^\]]+)\]", info)
        target = tmp / (soname[1] if soname else lib.name)
        if not target.exists():
            target.symlink_to(lib.resolve())
    env = dict(os.environ, LD_LIBRARY_PATH=work, HOME=work, XDG_CONFIG_HOME=work,
               XDG_CACHE_HOME=work, XDG_DATA_HOME=work, LC_ALL="C",
               ARDOUR_DLL_PATH=str(build / "libs"),
               ARDOUR_CONFIG_PATH=f"{root}:{build}:{build}/gtk2_ardour",
               ARDOUR_DATA_PATH=f"{root}/share:{build}:{build}/gtk2_ardour",
               ARDOUR_BACKEND_PATH=str(build / "libs/backends/dummy"),
               ARDOUR_PANNER_PATH=str(build / "libs/panners"))
    test = tmp / "test_dub_gain"
    subprocess.run(args + ["-o", test], check=True, env=env)
    for rate in ("48000", "44100", "96000"):
        subprocess.run([test, work, rate], check=True, env=env, timeout=45)
