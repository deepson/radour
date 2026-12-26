#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Build a private Linux A/B pair for record_guard_tail. No Waf or Cargo invocation."""

import argparse
import ast
import hashlib
import os
from pathlib import Path
import re
import subprocess

from record_guard import HERE, require


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--build-root", type=Path, default=HERE.parents[2])
    parser.add_argument("--cues-archive", type=Path, required=True, help="already built private libdaw_cues.a")
    parser.add_argument("--output", type=Path, required=True, help="new directory outside the source tree")
    args = parser.parse_args()
    root = args.build_root.resolve(strict=True)
    cues = args.cues_archive.resolve(strict=True)
    out = args.output.resolve()
    require(not out.is_relative_to(root), "use a dedicated temporary directory")
    build = root / "build"
    libs = build / "libs"
    ardour = libs / "ardour"
    original = ardour / "libardour.so.3"
    commit = "cfc4fce67bd8a4e307adcee1931c9a22cf98bdbc"
    units = ["session.cc", "session_process.cc", "session_transport.cc"]
    files = units + ["ardour/session.h", "ardour/disk_writer.h", "disk_writer.cc"]
    out.mkdir(mode=0o700)
    env = dict(os.environ, TMPDIR=str(out), LC_ALL="C")

    def read(*cmd):
        return subprocess.check_output(cmd, cwd=out, env=env, text=True)

    def undefined(path):
        return set(read("nm", "-D", "--undefined-only", path).splitlines())

    cache = {}
    for line in (build / "c4che/_cache.py").read_text().splitlines():
        key, _, value = line.partition(" = ")
        if key in ("CXX", "CXXFLAGS", "PREFIX", "DEFINES") or key.startswith("INCLUDES_"):
            cache[key] = ast.literal_eval(value)
    prefix = Path(cache["PREFIX"]) / "lib/ardour9"
    inc = ["libs/ardour", "libs", "libs/ctrl-interface/control_protocol", "session_utils",
           "build/libs", "build/libs/ardour", "build/libs/pbd"]
    for folder in ("libs", "libs/tk"):
        inc.extend(str(p) for p in (root / folder).iterdir() if p.is_dir())
    for key, value in cache.items():
        if key.startswith("INCLUDES_"):
            inc.extend(value)
    compile_flags = ["-I" + str(root / p) for p in dict.fromkeys(inc)] + cache["CXXFLAGS"]
    compile_flags += ["-D" + d for d in cache["DEFINES"]]
    compile_flags += ["-Wno-deprecated-declarations", "-fPIC", "-DLIBARDOUR_DLL_EXPORTS=1", '-DPACKAGE="libardour9"']
    objects = sorted(ardour.glob("*.1.o"))
    replace = {unit: objects.index(ardour / (unit + ".1.o")) for unit in units}
    internal = {"zita-resampler", "zita-convolver", "lua", "libltc", "staffpad", "fluidsynth"}
    archives = [cues] + sorted(ardour.glob("*.a")) + sorted(p for p in libs.glob("*/*.a") if p.parent.name in internal)
    deps = re.findall(r"NEEDED.*?\[(.*?)\]", read("readelf", "-d", original))
    require(deps, "no shared dependencies")
    # The VST editor entry points are supplied by the host. Require exactly
    # the original imports instead of linking a substitute GUI or fake stubs.
    imports = undefined(original)
    shared = objects + archives + [original] + [root / "libs/ardour" / p for p in files]
    snapshot = {}
    for p in files:
        snapshot[p] = read("git", "-C", root, "show", f"{commit}:libs/ardour/{p}")
        require((root / "libs/ardour" / p).read_text() == snapshot[p], f"different build input: {p}")

    def fingerprint(path):
        st = path.stat()
        return st.st_dev, st.st_ino, st.st_mtime_ns, st.st_size

    before = [fingerprint(p) for p in shared]
    layout = None
    for name in ("control", "candidate"):
        folder = out / name
        home = folder / "libs/ardour"
        (home / "ardour").mkdir(parents=True)
        for p in files:
            (home / p).write_text(snapshot[p])
        if name == "candidate":
            subprocess.run(["patch", "--batch", "--forward", "--fuzz=0", "-p1", "-i", HERE / "record_guard_tail.patch"],
                           cwd=folder, env=env, check=True)
        flags = cache["CXX"] + ["-I" + str(home)] + compile_flags

        def compile_one(src, obj, extra=()):
            subprocess.run(flags + list(extra) + ["-c", src, "-o", obj], cwd=folder, env=env, check=True)

        # The remaining .o files are reused. Verify that Session still fits
        # and the neighboring members on either side of the change did not move.
        (folder / "sizes.cc").write_text("""
#include "ardour/session.h"
#include "ardour/disk_writer.h"
using namespace ARDOUR;
extern "C" {
char layout_session[sizeof(Session)];
char layout_writer[sizeof(DiskWriter)];
char layout_left[__builtin_offsetof(Session, _silent)];
char layout_right[__builtin_offsetof(Session, _remaining_latency_preroll)];
}
""")
        compile_one("sizes.cc", "sizes.o", ["-fno-access-control", "-Wno-invalid-offsetof"])
        values = {row.split()[-1]: int(row.split()[1], 16)
                  for row in read("nm", "-S", folder / "sizes.o").splitlines() if " layout_" in row}
        require(len(values) == 4 and (layout is None or layout == values), f"layout changed: {values}")
        layout = values
        print(name, layout, flush=True)
        for unit, index in replace.items():
            objects[index] = folder / (unit + ".1.o")
            compile_one(home / unit, objects[index])
        so = folder / "libardour.so.3"
        cmd = cache["CXX"] + ["-shared", "-Wl,-soname,libardour.so.3", "-o", so] + objects
        cmd += ["-Wl,--start-group"] + archives + ["-Wl,--end-group", "-L" + str(prefix), "-Wl,-rpath-link," + str(prefix)]
        subprocess.run(cmd + ["-l:" + dep for dep in deps], cwd=folder, env=env, check=True)
        require(undefined(so) == imports, "different libardour imports, check build inputs")
        require(before == [fingerprint(p) for p in shared], "build changed during comparison")
        print(name, so, hashlib.sha256(so.read_bytes()).hexdigest(), flush=True)


if __name__ == "__main__":
    main()
