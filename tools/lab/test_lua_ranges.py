# SPDX-License-Identifier: GPL-3.0-or-later
"""Run the native Lua range action in a temporary profile, with Dummy only."""
import argparse
import ast
import os
from pathlib import Path
import re
import subprocess
import tempfile


root = Path(__file__).resolve().parents[2]
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--build-root", type=Path, default=root, help="checkout with matching Waf and Rust builds")
parser.add_argument("--from-source", action="store_true", help="compile D7 Lua bindings against a matching libardour")
parser.add_argument("--sanitize", action="store_true", help="instrument the adapter and test with ASan and UBSan")
options = parser.parse_args()
if options.sanitize and not options.from_source:
    parser.error("--sanitize requires --from-source")
base = options.build_root.resolve()
build = base / "build"
cache = {}
for line in (build / "c4che/_cache.py").read_text().splitlines():
    key, _, value = line.partition(" = ")
    if key in {"CXX", "CXXFLAGS", "DEFINES"} or key.startswith("INCLUDES_"):
        cache[key] = ast.literal_eval(value)

includes = [root / "libs/ardour/test", root / "libs", build / "libs"]
for prefix in [root / "libs", build / "libs"]:
    for subdir in ["", "ctrl-interface"]:
        includes.extend(p for p in (prefix / subdir).iterdir() if p.is_dir())
for key, paths in cache.items():
    if key.startswith("INCLUDES_"):
        includes.extend(p for p in paths if p)

# Keep Waf's ABI (including NDEBUG). Compile one translation unit at a time.
flags = cache["CXXFLAGS"] + ["-O1", "-fPIC", "-Wno-deprecated-declarations", "-pthread"]
flags += ["-D" + d for d in cache["DEFINES"]] + ["-I" + str(p) for p in dict.fromkeys(includes)]
sources = ["tools/lab/test_lua_ranges.cc", "libs/ardour/test/test_ui.cc"]
if options.from_source:
    sources += ["libs/ardour/luabindings.cc", "libs/ardour/dawlab_lua_cues.cc"]
if any(d.startswith("LXVST_SUPPORT") for d in cache["DEFINES"]):
    sources.append("libs/ardour/test/dummy_lxvst.cc")
libs = [base / "rust-daw/target/release/libdaw_cues.a", "-ldl", "-lm"] if options.from_source else []
for lib in ["ardour", "evoral", "temporal", "pbd"]:
    libs.extend(["-L" + str(build / "libs" / lib), "-l" + lib])
if options.from_source:
    libs += ["-L" + str(build / "libs/midi++2"), "-lmidipp", "-llo", "-lvamp-hostsdk"]
libs += [build / "libs/lua/libliblua.a"]
libs += subprocess.check_output(["pkg-config", "--libs", "giomm-2.4", "libxml-2.0"], text=True).split()

with tempfile.TemporaryDirectory(prefix="dawlab-ranges-") as work:
    tmp = Path(work)
    for lib in (build / "libs").rglob("lib*.so"):
        info = subprocess.check_output(["readelf", "-d", lib], text=True, env=dict(os.environ, LC_ALL="C"))
        soname = re.search(r"SONAME.*?\[([^\]]+)\]", info)
        target = tmp / (soname[1] if soname else lib.name)
        if not target.exists():
            target.symlink_to(lib.resolve())
    env = dict(PATH=os.environ["PATH"], HOME=work, TMPDIR=work, LC_ALL="C", LD_LIBRARY_PATH=work,
               XDG_CONFIG_HOME=work, XDG_CACHE_HOME=work, XDG_DATA_HOME=work, XDG_RUNTIME_DIR=work,
               ARDOUR_NO_PATCHFILES="1", ARDOUR_DLL_PATH=str(build / "libs"),
               ARDOUR_CONFIG_PATH=f"{root}:{build}:{build}/gtk2_ardour",
               ARDOUR_DATA_PATH=f"{root}/share:{build}:{build}/gtk2_ardour",
               ARDOUR_BACKEND_PATH=str(build / "libs/backends/dummy"),
               ARDOUR_PANNER_PATH=str(build / "libs/panners"))
    test = tmp / "test_lua_ranges"
    sanitize = ["-fsanitize=address,undefined", "-fno-omit-frame-pointer"] if options.sanitize else []
    objects = []
    for source in sources:
        name = Path(source).name
        obj = tmp / (name + ".o")
        extra = ["-O0"] if name == "luabindings.cc" else []
        if name in {"dawlab_lua_cues.cc", "test_lua_ranges.cc"}:
            extra += sanitize
        subprocess.run(cache["CXX"] + flags + extra + ["-c", source, "-o", obj], cwd=root, env=env, check=True)
        objects.append(obj)
    subprocess.run(cache["CXX"] + sanitize + objects + libs + ["-pthread", "-o", test], cwd=tmp, env=env, check=True)
    if options.sanitize:
        env.update(ASAN_OPTIONS="detect_leaks=0", UBSAN_OPTIONS="halt_on_error=1")
    subprocess.run([test, work, root / "share/scripts"], cwd=tmp, env=env, check=True, timeout=45)
    if any(p.is_file() for p in (tmp / "Cues").rglob("audiofiles/*")):
        raise RuntimeError("Unexpected audio files in the saved session")
