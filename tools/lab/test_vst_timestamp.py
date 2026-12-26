#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Link the VST timestamp checks against an existing Waf build, with no plugin scan."""
import ast
from pathlib import Path
import subprocess
import tempfile


ROOT = Path(__file__).resolve().parents[2]
LIBS = ROOT / "build/libs"


def run(tmp):
    env = {"PATH": "/usr/bin:/bin", "LC_ALL": "C.UTF-8", "HOME": str(tmp),
           "TMPDIR": str(tmp), "XDG_CACHE_HOME": str(tmp / "cache"),
           "XDG_CONFIG_HOME": str(tmp / "config"), "XDG_DATA_HOME": str(tmp / "data")}
    config = {}
    for line in (ROOT / "build/c4che/_cache.py").read_text().splitlines():
        name, _, value = line.partition(" = ")
        if name in {"CXX", "CXXFLAGS", "DEFINES"} or name.startswith("INCLUDES_"):
            config[name] = ast.literal_eval(value)
    includes = ["libs", "build/libs"]
    for parent in (LIBS, ROOT / "libs"):
        includes += [str(p) for p in parent.iterdir() if p.is_dir()]
    for name, dirs in config.items():
        if name.startswith("INCLUDES_"):
            includes.extend(p for p in dirs if p)

    # Keep the Waf ABI and link against the local SONAMEs, never start Ardour.
    libpath = ":".join(sorted({str(p.parent) for p in LIBS.rglob("lib*.so")}))
    binary = tmp / "test_vst_timestamp"
    args = config["CXX"] + config["CXXFLAGS"] + ["-O1", "-Wno-deprecated-declarations", "-pthread"]
    args += ["-D" + d for d in config["DEFINES"]] + ["-I" + p for p in dict.fromkeys(includes)]
    args += ["tools/lab/test_vst_timestamp.cc", "-o", binary, "-Wl,-rpath-link," + libpath]
    if "LXVST_SUPPORT=1" in config["DEFINES"]:
        args.append("libs/ardour/test/dummy_lxvst.cc")
    for lib in ("ardour", "pbd"):
        args.extend(["-L" + str(LIBS / lib), "-l" + lib])
    args += subprocess.check_output(["pkg-config", "--libs", "giomm-2.4", "libxml-2.0"],
                                    text=True, env=env).split()
    subprocess.run(args, cwd=ROOT, env=env, check=True, timeout=90)
    result = subprocess.run([binary], cwd=tmp, env=dict(env, LD_LIBRARY_PATH=libpath),
                            stderr=subprocess.PIPE, text=True, timeout=20)
    # The intentionally truncated XML generates expected libxml diagnostics.
    if result.returncode:
        print(result.stderr, end="")
        raise SystemExit(result.returncode)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="vst-timestamp-") as work:
        run(Path(work))
