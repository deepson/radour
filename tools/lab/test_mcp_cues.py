# SPDX-License-Identifier: GPL-3.0-or-later
"""Run MCP cue tests against a temporary libardour session. No listening socket."""
import ast
from contextlib import contextmanager
import os
from pathlib import Path
import re
import subprocess
import tempfile

root = Path(__file__).resolve().parents[2]


def compile_args(source):
    cache = {}
    for line in (root / "build/c4che/_cache.py").read_text().splitlines():
        key, _, value = line.partition(" = ")
        if key in {"CXX", "CXXFLAGS", "DEFINES"} or key.startswith("INCLUDES_"):
            cache[key] = ast.literal_eval(value)

    includes = ["libs/surfaces/mcp_http", "libs/ardour/test", "libs", "build/libs"]
    for prefix in ["build/libs", "libs"]:
        for subdir in ["", "ctrl-interface"]:
            includes.extend(str(p) for p in (root / prefix / subdir).iterdir() if p.is_dir())
    for key, paths in cache.items():
        if key.startswith("INCLUDES_"):
            includes.extend(p for p in paths if p)
    args = cache["CXX"] + cache["CXXFLAGS"] + ["-O1", "-Wno-deprecated-declarations", "-pthread"]
    args += ["-D" + d for d in cache["DEFINES"]] + ["-I" + p for p in dict.fromkeys(includes)]
    args += ["libs/surfaces/mcp_http/mcp_cues.cc", source, "libs/ardour/test/test_ui.cc"]
    if any(d.startswith("LXVST_SUPPORT") for d in cache["DEFINES"]):
        args.append("libs/ardour/test/dummy_lxvst.cc")
    args += ["rust-daw/target/release/libdaw_cues.a", "-ldl", "-lm"]
    for lib in ["ardour", "evoral", "temporal", "pbd"]:
        args.extend(["-Lbuild/libs/" + lib, "-l" + lib])
    args += subprocess.check_output(["pkg-config", "--libs", "giomm-2.4", "libxml-2.0"], text=True).split()
    if any(d.startswith("HAVE_WEBSOCKETS=") for d in cache["DEFINES"]):
        args += subprocess.check_output(["pkg-config", "--libs", "libwebsockets"], text=True).split()
    return args


@contextmanager
def probe(source):
    """Build once and run each invocation with a separate disposable profile."""
    with tempfile.TemporaryDirectory(prefix="mcp-cues-") as work:
        # Recreate SONAME links for an uninstalled Waf build without modifying it.
        tmp = Path(work)
        for lib in (root / "build/libs").rglob("lib*.so"):
            info = subprocess.check_output(["readelf", "-d", lib], text=True, env=dict(os.environ, LC_ALL="C"))
            soname = re.search(r"SONAME.*?\[([^\]]+)\]", info)
            target = tmp / (soname[1] if soname else lib.name)
            if not target.exists():
                target.symlink_to(lib.resolve())
        test = tmp / Path(source).stem
        subprocess.run(compile_args(source) + ["-o", test], cwd=root, check=True,
                       env=dict(os.environ, HOME=work, XDG_CACHE_HOME=work, LD_LIBRARY_PATH=work, LC_ALL="C"))

        def run(*arguments, timeout=45, capture=False):
            with tempfile.TemporaryDirectory(dir=tmp) as profile:
                env = dict(os.environ, LD_LIBRARY_PATH=work, HOME=profile, XDG_CONFIG_HOME=profile,
                           XDG_CACHE_HOME=profile, XDG_DATA_HOME=profile, XDG_STATE_HOME=profile, LC_ALL="C",
                           ARDOUR_DLL_PATH=str(root/"build/libs"),
                           ARDOUR_CONFIG_PATH=f"{root}:{root}/build:{root}/build/gtk2_ardour",
                           ARDOUR_DATA_PATH=f"{root}/share:{root}/build:{root}/build/gtk2_ardour",
                           ARDOUR_BACKEND_PATH=str(root/"build/libs/backends/dummy"),
                           ARDOUR_PANNER_PATH=str(root/"build/libs/panners"))
                return subprocess.run([test, profile, *arguments], cwd=root, check=True, env=env,
                                      timeout=timeout, encoding="utf-8", errors="replace",
                                      stdout=subprocess.PIPE if capture else None).stdout

        yield run


if __name__ == "__main__":
    # Keep the actual early stop in the cue test. The second probe forces
    # queue ownership transitions which depend on timing in normal playback.
    for source in ("tools/lab/test_mcp_cues.cc", "tools/lab/test_session_events.cc"):
        with probe(source) as run:
            try:
                output = run(capture=True)
            except subprocess.CalledProcessError as error:
                print(error.stdout or "", end="", flush=True)
                raise
            print(output, end="", flush=True)
            if "has no trash collector" in output:
                raise RuntimeError(f"{source} left a cross-thread event pool in use")
