#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Recompile just the X11 VST3 UI and relink two disposable GTK executables."""
import argparse
import ast
import hashlib
from pathlib import Path
import re
import shutil
import subprocess as sp

HERE = Path(__file__).resolve().parent
TREE = HERE.parents[4]
BUILD = TREE / "build"
UI = BUILD / "gtk2_ardour"
SRC = TREE / "gtk2_ardour"
APP = "ardour-9.8.10"
UNIT = "vst3_x11_plugin_ui.cc"
ORIGINAL = "5320d66f6e1ddd8bc32e632c4e5a15e5460224d2745f90a21f678a0b7de363ad"
CUES = TREE / "rust-daw/target/release/libdaw_cues.a"
CACHE = BUILD / "c4che/_cache.py"


def sha(p):
    return hashlib.sha256(p.read_bytes()).hexdigest()


def objects():
    spec = ast.parse((SRC / "wscript").read_text())
    names, = [ast.literal_eval(node.value) for node in spec.body if isinstance(node, ast.Assign)
              and getattr(node.targets[0], "id", None) == "gtk2_ardour_sources"]
    names.extend("lab_plugin_dialog.cc lab_installer.cc lab_scan_windows.cc lab_scan_paths.cc lab_rt_inspector.cc "
                 "lab_monitor.cc bundle_env_linux.cc lv2_plugin_ui.cc linux_vst_gui_support.cc lxvst_plugin_ui.cc "
                 "vst_plugin_ui.cc vst3_plugin_ui.cc vst3_x11_plugin_ui.cc".split())
    paths = [UI / (name + ".1.o") for name in names]
    # Retired lab_plugin_policy.cc may still have an object in incremental builds.
    existing = set(UI.glob("*.1.o")) - {UI / "lab_plugin_policy.cc.1.o"}
    if len(set(paths)) != len(paths) or set(paths) != existing:
        raise RuntimeError(f"Unexpected Waf objects: {set(paths) ^ existing}")
    return paths


def flags():
    cfg = {}
    for line in CACHE.read_text().splitlines():
        key, _, val = line.partition(" = ")
        if key in ("CXX", "CXXFLAGS", "DEFINES", "DATADIR", "SYSCONFDIR") or key.startswith("INCLUDES_"):
            cfg[key] = ast.literal_eval(val)
    if cfg["CXX"] != ["/usr/bin/g++"] or "-DNDEBUG" not in cfg["CXXFLAGS"]:
        raise RuntimeError("Expected release GCC build")
    includes = [UI, SRC, TREE / "libs/tk/ydk/x11", TREE / "libs/tk/ydk/ydk"]
    for root in (TREE / "libs", BUILD / "libs"):
        includes.extend([root, root / "tk"])
        includes.extend(d for d in sorted(root.glob("*")) if d.is_dir())
        includes.extend(d for d in sorted(root.glob("tk/*")) if d.is_dir())
    for key, paths in cfg.items():
        if key.startswith("INCLUDES_"):
            includes.extend(p for p in paths if p)
    return cfg["CXXFLAGS"] + ["-pthread", "-Wno-deprecated-declarations", "-DDAWLAB_VIDEO=1",
            '-DPACKAGE="gtk2_ardour9"', f'-DDATA_DIR="{cfg["DATADIR"]}"', f'-DCONFIG_DIR="{cfg["SYSCONFDIR"]}"',
            '-DLOCALEDIR=""', "-DDAWLAB_RESIZE_TRACE"] + ["-D" + d for d in cfg["DEFINES"]] + [
            "-I" + str(p) for p in dict.fromkeys(includes)]


def build(studio, out):
    lib = studio / "lib/ardour9"
    if (sha(UI / APP) != ORIGINAL or sha(lib / APP) != ORIGINAL or
            sha(SRC / UNIT) != "a5f610ff60009fdadd0e860d0831f8d5984dd7d1702f01001f3c04c89ff3a59b"):
        raise RuntimeError("Expected matching Studio 63 UI source and binary")
    objs = objects()
    inputs = [*objs, CUES, CACHE, UI / APP, SRC / UNIT, HERE / "resize.patch", HERE / "vst3_resize_target.h"]
    before = {p: sha(p) for p in inputs}
    out.mkdir(mode=0o700)
    env = dict(PATH="/usr/bin:/bin", LC_ALL="C", HOME=str(out), TMPDIR=str(out))

    def run(*cmd):
        return sp.run(cmd, check=True, cwd=out, env=env, stdout=sp.PIPE, text=True, timeout=120).stdout

    def needed(path):
        return re.findall(r"NEEDED.*?\[([^]]+)\]", run("/usr/bin/readelf", "-d", path))

    gxx = "/usr/bin/g++"
    run(gxx, "-std=c++17", "-Wall", "-Wextra", "-Werror", HERE / "test_target.cc", "-o", "test-target")
    run(out / "test-target")
    shutil.copyfile(SRC / UNIT, out / UNIT)
    shutil.copyfile(HERE / "vst3_resize_target.h", out / "vst3_resize_target.h")
    run("/usr/bin/patch", "--batch", "--fuzz=0", "--forward", UNIT, HERE / "resize.patch")
    # Compile an isolated version of the actual callback bodies against stubs.
    source = (out / UNIT).read_text()
    scope = source[source.index("#if defined(__linux__) && !defined(DAWLAB_RESIZE_CONTROL)"):
                   source.index("VST3X11PluginUI::VST3X11PluginUI")]
    methods = source[source.index("void\nVST3X11PluginUI::view_size_allocate"):
                     source.index("bool\nVST3X11PluginUI::on_window_show")]
    (out / "methods.inc").write_text(scope + methods)
    glib = run("/usr/bin/pkg-config", "--cflags", "--libs", "glibmm-2.4").split()
    run(gxx, "-std=c++17", "-DHAVE_SIGCPP2_12_1", "-I.", "-I" + str(TREE / "libs/pbd"),
        HERE / "test_callbacks.cc", *glib, "-o", "test-callbacks")
    run(out / "test-callbacks")
    deps = needed(lib / APP)
    for mode in ("control", "gtk"):
        unit = out / (mode + ".o")
        app = out / mode
        extra = ["-DDAWLAB_RESIZE_CONTROL"] if mode == "control" else []
        run(gxx, *flags(), *extra, "-c", UNIT, "-o", unit)
        link = [unit if obj.name == UNIT + ".1.o" else obj for obj in objs]
        run(gxx, "-pthread", "-o", app, *link, CUES, "-L" + str(lib), "-Wl,-rpath-link," + str(lib),
            "-Wl,--no-as-needed", *["-l:" + name for name in deps])
        if needed(app) != deps:
            raise RuntimeError("Dependency set changed")
        print(mode, sha(app), flush=True)
    if {p: sha(p) for p in inputs} != before:
        raise RuntimeError("Concurrent change to build inputs")
    with (out / "SHA256SUMS").open("x") as f:
        for name in ("control", "gtk", "control.o", "gtk.o", UNIT, "vst3_resize_target.h"):
            print(sha(out / name), " " + name, file=f)


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    cli.add_argument("--studio", type=Path, required=True)
    cli.add_argument("--out", type=Path, required=True)
    opt = cli.parse_args()
    build(opt.studio.resolve(strict=True), opt.out.parent.resolve(strict=True) / opt.out.name)
