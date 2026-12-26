# SPDX-License-Identifier: GPL-3.0-or-later
"""Build and run the headless canvas test using a configured Linux build."""
import ast
import os
from pathlib import Path
import re
import subprocess
import tempfile

os.chdir(Path(__file__).resolve().parents[2])
cache = {}
for line in Path("build/c4che/_cache.py").read_text().splitlines():
    key, _, value = line.partition(" = ")
    if key in {"CXX", "CXXFLAGS", "DEFINES"}:
        cache[key] = ast.literal_eval(value)

includes = ["gtk2_ardour", "libs", "libs/pbd", "build/libs/pbd", "libs/canvas", "libs/gtkmm2ext"]
includes.extend(str(p) for p in Path("libs/tk").iterdir() if p.is_dir())

def run_canvas_test(name):
    args = cache["CXX"] + cache["CXXFLAGS"] + ["-O1", "-Wno-deprecated-declarations"]
    args += ["-D" + d for d in cache["DEFINES"]] + ["-I" + p for p in includes]
    args += [f"tools/lab/{name}.cc", "-Lbuild/libs/canvas", "-lcanvas", "-Lbuild/libs/pbd", "-lpbd"]
    args += subprocess.check_output(["pkg-config", "--cflags", "--libs", "pangomm-1.4", "giomm-2.4", "libxml-2.0"], text=True).split()

    with tempfile.TemporaryDirectory() as tmp:
        # The uninstalled Waf libraries can lack their versioned symlinks.
        for pattern in ["*/lib*.so", "tk/*/lib*.so"]:
            for lib in Path("build/libs").glob(pattern):
                info = subprocess.check_output(["readelf", "-d", lib], text=True, env=dict(os.environ, LC_ALL="C"))
                soname = re.search(r"SONAME.*?\[([^\]]+)\]", info)
                if soname:
                    (Path(tmp) / soname[1]).symlink_to(lib.resolve())
        env = dict(os.environ, LD_LIBRARY_PATH=tmp)
        test = Path(tmp) / name
        subprocess.run(args + ["-o", test], check=True, env=env)
        subprocess.run([test], check=True, env=env)


if __name__ == "__main__":
    run_canvas_test("test_dub_canvas")
    print("Dubbing canvas test passed")
