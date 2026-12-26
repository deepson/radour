# SPDX-License-Identifier: GPL-3.0-or-later
"""Build a test-only libardour.so.3 in a new directory, without modifying a source or install tree."""
import argparse
import ast
import hashlib
import os
from pathlib import Path
import re
import shutil
import subprocess

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("tree", type=Path)
parser.add_argument("cues", type=Path, help="private libdaw_cues.a")
parser.add_argument("output", type=Path, help="new directory under a private scratch directory")
version = parser.add_mutually_exclusive_group()
version.add_argument("--v2", action="store_true", help="use the indexed queue and per-thread dispatch patch")
version.add_argument("--control", action="store_true", help="recompile the same three files without patches")
args = parser.parse_args()
tree = args.tree.resolve(strict=True)
cues = args.cues.resolve(strict=True)
target = args.output.resolve()
target.mkdir()
patch = Path(__file__).with_name("port-save-v2.patch" if args.v2 else "port-save.patch").resolve(strict=True)
build = tree / "build"
config = build / "c4che/_cache.py"
cache = {}
for line in config.read_text().splitlines():
    key, _, value = line.partition(" = ")
    if key in {"CXX", "CXXFLAGS", "DEFINES", "LIBDIR"} or key.startswith("INCLUDES_"):
        cache[key] = ast.literal_eval(value)
lib = Path(cache["LIBDIR"]) / "ardour9"
sources = ("port.cc", "port_engine_shared.cc", "port_manager.cc")
headers = ("ardour/port_engine_shared.h", "ardour/port_manager.h")
origin = tree / "libs/ardour"
local = target / "libs/ardour"


def inputs():
    paths = [config, patch, lib / "libardour.so.3", cues]
    paths.extend(origin / name for name in (*sources, *headers))
    paths.extend((build / "libs/ardour").glob("*.1.o"))
    paths.extend((build / "libs").glob("*/*.a"))
    return {p: p.stat().st_mtime_ns for p in paths}


def run(cmd):
    subprocess.run(cmd, check=True, cwd=target)


before = inputs()
(local / "ardour").mkdir(parents=True)
for name in (*sources, *headers):
    shutil.copyfile(origin / name, local / name)
if not args.control:
    apply = ["git", "apply", "--no-index", "--whitespace=error-all"]
    run(apply + ["--check", patch])
    run(apply + [patch])
    if args.v2:
        for name in ("port_connection_batch.h", "port_event_scope.h"):
            if not (local / name).is_file():
                raise RuntimeError(f"Missing private header {name}")
    for name in (*sources, *headers):
        if (origin / name).read_bytes() == (local / name).read_bytes():
            raise RuntimeError(f"Patch did not modify private copy of {name}")
includes = [tree / "libs", build / "libs", build / "libs/ardour", build / "libs/pbd"]
includes.extend(d for d in (tree / "libs").iterdir() if d.is_dir())
for key, paths in cache.items():
    if key.startswith("INCLUDES_"):
        includes.extend(p for p in paths if p)
cxx = cache["CXX"] + cache["CXXFLAGS"] + ["-pthread", "-Wno-deprecated-declarations", "-fPIC",
        '-DPACKAGE="ardour9"', '-DLIBARDOUR="ardour9"', "-DLIBARDOUR_DLL_EXPORTS"]
cxx += ["-D" + d for d in cache["DEFINES"]] + ["-I" + str(p) for p in dict.fromkeys(includes)]
patched = cache["CXX"] + ["-I" + str(local)] + cxx[len(cache["CXX"]):]


# This is a mixed-object experiment, never a substitute for rebuilding header dependents.
def layout(flags):
    source = target / "layout.cc"
    source.write_text(r"""#include "ardour/audioengine.h"
#include "ardour/port_engine_shared.h"
#include <cstddef>
#include <cstdio>
struct Fields : ARDOUR::PortManager {
    static void report () {
        printf ("%zu %zu %zu %zu %zu\n", sizeof (PortManager), sizeof (ARDOUR::AudioEngine),
                sizeof (ARDOUR::PortEngineSharedImpl), offsetof (Fields, _port_remove_in_progress),
                offsetof (Fields, _port_deletions_pending));
    }
};
int main () { Fields::report (); }
""")
    exe = target / "layout"
    run(flags + ["-Wno-invalid-offsetof", source, "-o", exe])
    return subprocess.check_output([exe], cwd=target, text=True).strip()


original, changed = layout(cxx), layout(patched)
if original != changed:
    raise RuntimeError(f"Object layout changed ({original} != {changed}), rebuild all dependents")
print("Layout check:", original, flush=True)
objects = sorted(p for p in before if p.suffix == ".o")
for name in sources:
    index = objects.index(build / "libs/ardour" / (name + ".1.o"))
    objects[index] = target / (name + ".1.o")
    print("Compiling", name, flush=True)
    run(patched + ["-c", local / name, "-o", objects[index]])
archives = [cues]
for folder in ("ardour", "fluidsynth", "libltc", "lua", "staffpad", "zita-resampler", "zita-convolver"):
    archives += sorted((build / "libs" / folder).glob("*.a"))
dynamic = subprocess.check_output(["readelf", "-d", lib / "libardour.so.3"], text=True,
                                  env=dict(os.environ, LC_ALL="C"))
deps = ["-l:" + name for name in re.findall(r"NEEDED.*?\[([^]]+)\]", dynamic)]
library = target / "libardour.so.3"
run(cache["CXX"] + ["-shared", "-pthread", "-Wl,-soname,libardour.so.3",
    "-o", library, *objects, "-Wl,--start-group", *archives, "-Wl,--end-group",
    "-L" + str(lib), "-Wl,-rpath-link," + str(lib), *deps])
if before != inputs():
    raise RuntimeError("Inputs changed during relink")
print(library, hashlib.sha256(library.read_bytes()).hexdigest())
