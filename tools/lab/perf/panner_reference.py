#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""MIX-03. Check the Rust panner with real Waf panners and a private Dummy session.

From the Git root run python3 -B tools/lab/perf/panner_reference.py --tree WAF_TREE.
The configured tree must have built the session utilities and panners. No install
is needed. No device, display, network or user session is exposed to the probe.
"""
import argparse
import ast
import hashlib
import os
from pathlib import Path
import re
import subprocess as sp
import tempfile


HERE = Path(__file__).resolve().parent
PROJECT = HERE.parents[2]
PLUGINS = ("1in2out/libpan1in2out.so", "2in2out/libpan2in2out.so",
           "stereobalance/libpanbalance.so")


def compile_probe(tree, work):
    build = tree / "build"
    cache = {}
    for line in (build / "c4che/_cache.py").read_text().splitlines():
        key, _, value = line.partition(" = ")
        if key in ("CXX", "CXXFLAGS", "DEFINES") or key.startswith("INCLUDES_"):
            cache[key] = ast.literal_eval(value)

    # Keep ABI settings including NDEBUG. Relocated Waf trees can have a stale
    # absolute -I pointing at the original checkout.
    flags = [f for f in cache["CXXFLAGS"] if not f.startswith("-I")]
    flags += ["-D" + d for d in cache["DEFINES"]]
    includes = [tree, tree / "session_utils"]
    for base in (tree / "libs", build / "libs"):
        includes.append(base)
        for folder in (base, base / "ctrl-interface", base / "tk"):
            if folder.is_dir():
                includes.extend(p for p in sorted(folder.iterdir()) if p.is_dir())
    for key, paths in cache.items():
        if key.startswith("INCLUDES_"):
            includes.extend(tree / p for p in paths if p)
    flags += ["-I" + str(p) for p in dict.fromkeys(includes)]
    flags += ["-O1", "-Wno-deprecated-declarations", "-fno-fast-math", "-pthread"]
    native = [HERE / "panner_reference.cc", build / "session_utils/common.cc.1.o"]
    libs = build / "libs"
    # Resolve SONAMEs in a disposable directory, including uninstalled builds
    # with missing versioned symlinks. Do not mix in libraries from a prefix.
    links = work / "lib"
    links.mkdir()
    folders = (libs, libs / "tk", libs / "ctrl-interface")
    for so in sorted(p for folder in folders for p in folder.glob("*/lib*.so")):
        dynamic = sp.check_output(["readelf", "-d", so], text=True, env={"LC_ALL": "C"})
        soname = re.search(r"SONAME.*?\[([^\]]+)\]", dynamic)
        name = soname[1] if soname else so.name
        if not re.fullmatch(r"lib[\w.+-]+", name):
            raise ValueError(f"Unexpected SONAME {name}")
        for alias in {name, so.name}:
            (links / alias).symlink_to(so.resolve(strict=True))
    ld = [f"-L{links}", f"-Wl,-rpath-link,{links}", "-lardour", "-lpbd", "-levoral",
          "-ltemporal", "-lmidipp", "-ldl"]
    ld += sp.check_output(["pkg-config", "--libs", "glibmm-2.4", "giomm-2.4", "libxml-2.0"],
                          text=True).split()
    sp.run(cache["CXX"] + flags + native + ld + ["-o", "probe"], cwd=work, check=True, timeout=120)
    return links


def render(tree, work, links):
    libs = tree / "build/libs"
    job = work / "job"
    job.mkdir()
    cmd = ["bwrap", "--unshare-net", "--unshare-pid", "--new-session", "--die-with-parent",
           "--clearenv", "--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp", "--tmpfs", "/run"]
    for loc in ("/usr", "/bin", "/lib", "/lib64", "/etc"):
        if Path(loc).exists():
            cmd += ["--ro-bind", loc, loc]
    for link in sorted(links.iterdir()):
        cmd += ["--ro-bind", link.resolve(), "/engine/" + link.name]
    cmd += ["--ro-bind", libs / "backends/dummy/libdummy_audiobackend.so",
            "/engine/backends/libdummy_audiobackend.so",
            "--ro-bind", tree / "system_config", "/config/system_config",
            "--ro-bind", tree / "share", "/share",
            "--ro-bind", work / "probe", "/probe", "--bind", job, "/job", "--chdir", "/job"]
    for i, rel in enumerate(PLUGINS):
        cmd += ["--ro-bind", libs / "panners" / rel, f"/engine/panners/libpan{i}.so"]
    env = {"PATH": "/usr/bin:/bin", "LC_ALL": "C", "TZ": "UTC", "LD_LIBRARY_PATH": "/engine",
           "ARDOUR_DLL_PATH": "/engine", "ARDOUR_BACKEND_PATH": "/engine/backends",
           "ARDOUR_PANNER_PATH": "/engine/panners", "ARDOUR_NO_PATCHFILES": "1",
           "ARDOUR_CONFIG_PATH": "/config", "ARDOUR_DATA_PATH": "/share"}
    for key in ("HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_DATA_HOME", "XDG_STATE_HOME",
                "XDG_RUNTIME_DIR", "TMPDIR", "LV2_PATH", "LADSPA_PATH", "LXVST_PATH", "VST_PATH",
                "VST3_PATH", "VAMP_PATH"):
        (job / key).mkdir(mode=0o700)
        env[key] = "/job/" + key
    for key, value in env.items():
        cmd += ["--setenv", key, value]
    sp.run(cmd + ["--", "/probe"], check=True, timeout=30)
    return job / "reference.bin"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tree", required=True, type=Path)
    args = parser.parse_args()
    tree = args.tree.resolve(strict=True)
    for rel in ("ardour/libardour.so", *("panners/" + p for p in PLUGINS)):
        print(rel, hashlib.sha256((tree / "build/libs" / rel).read_bytes()).hexdigest(), flush=True)
    with tempfile.TemporaryDirectory(prefix="radour-pan-") as tmp:
        work = Path(tmp)
        reference = render(tree, work, compile_probe(tree, work))
        sp.run([PROJECT / "rust-daw/dev.sh", "test", "--locked", "-p", "daw-lab-audio",
                "--test", "panner", "--", "--include-ignored", "--nocapture"],
               cwd=PROJECT, env=dict(os.environ, RADOUR_PAN_REFERENCE=str(reference)), check=True)


if __name__ == "__main__":
    main()
