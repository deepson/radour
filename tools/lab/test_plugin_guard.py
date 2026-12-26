#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Linux guard tests. Pass --ardour for a prebuilt libardour with VST3 and Dummy."""
import argparse
import ast
import os
from pathlib import Path
import re
import shlex
import subprocess
import tempfile
from xml.etree import ElementTree as ET

ROOT = Path(__file__).resolve().parents[2]
SOURCES = ["libs/ardour/lab_plugin_guard.cc", "libs/ardour/lab_plugin_policy.cc",
           "tools/lab/test_plugin_guard.cc"]


def compile_test(tmp, env, ardour, sanitize):
    if not ardour:
        args = shlex.split(os.environ.get("CXX", "c++"))
        args += ["-std=c++17", "-Wall", "-Wextra", "-Wpedantic", "-Werror",
                 "-DDAWLAB_GUARD_STANDALONE", "-Igtk2_ardour", "-Ilibs/ardour", *SOURCES]
        if sanitize:
            args += ["-fsanitize=address,undefined", "-fno-sanitize-recover=all", "-fno-omit-frame-pointer"]
            env["ASAN_OPTIONS"] = "detect_leaks=0"  # LSan needs ptrace outside the sandbox
        args += shlex.split(subprocess.check_output(
            ["pkg-config", "--cflags", "--libs", "glib-2.0"], text=True, env=env))
    else:
        build = Path(os.environ.get("DAWLAB_BUILD", ROOT / "build")).resolve()
        cache = {}
        for line in (build / "c4che/_cache.py").read_text().splitlines():
            key, _, value = line.partition(" = ")
            if key in {"CXX", "CXXFLAGS", "DEFINES", "VST3_SUPPORT", "LXVST_SUPPORT"} or key.startswith("INCLUDES_"):
                cache[key] = ast.literal_eval(value)
        if not cache["VST3_SUPPORT"]:
            raise RuntimeError("The session test requires a VST3-enabled build")
        includes = ["gtk2_ardour", "libs/ardour/test", "libs", str(build / "libs")]
        for base in (build / "libs", ROOT / "libs"):
            for folder in (base, base / "ctrl-interface"):
                includes.extend(str(p) for p in folder.iterdir() if p.is_dir())
        for key in cache:
            if key.startswith("INCLUDES_"):
                includes.extend(p for p in cache[key] if p)
        args = cache["CXX"] + cache["CXXFLAGS"] + ["-O0", "-Wno-deprecated-declarations", "-pthread"]
        args += ["-D" + d for d in cache["DEFINES"]] + ["-I" + p for p in dict.fromkeys(includes)]
        args += [*SOURCES, "libs/ardour/test/test_ui.cc"]
        if cache["LXVST_SUPPORT"]:
            args.append("libs/ardour/test/dummy_lxvst.cc")
        for lib in ("ardour", "evoral", "temporal", "pbd"):
            args.extend(["-L" + str(build / "libs" / lib), "-l" + lib])
        args += shlex.split(subprocess.check_output(
            ["pkg-config", "--libs", "giomm-2.4", "libxml-2.0"], text=True, env=env))
        for lib in (build / "libs").rglob("lib*.so"):
            info = subprocess.check_output(["readelf", "-d", lib], text=True, env=env)
            soname = re.search(r"SONAME.*?\[([^\]]+)\]", info)
            target = tmp / (soname[1] if soname else lib.name)
            if not target.exists():
                target.symlink_to(lib.resolve())
        env.update(LD_LIBRARY_PATH=str(tmp), ARDOUR_DLL_PATH=str(build / "libs"),
                   ARDOUR_CONFIG_PATH=f"{ROOT}:{build}:{build}/gtk2_ardour",
                   ARDOUR_DATA_PATH=f"{ROOT}/share:{build}:{build}/gtk2_ardour",
                   ARDOUR_BACKEND_PATH=str(build / "libs/backends/dummy"),
                   ARDOUR_PANNER_PATH=str(build / "libs/panners"))
    binary = tmp / "guard"
    subprocess.run(args + ["-o", binary], cwd=ROOT, env=env, check=True)
    return binary


def verify(tmp, ardour, sanitize):
    env = dict(PATH=os.environ["PATH"], LC_ALL="C", TMPDIR=str(tmp), HOME=str(tmp))
    binary = compile_test(tmp, env, ardour, sanitize)

    def run(mode):
        cwd = tmp / ("unit" if mode == "unit" else "engine")
        cwd.mkdir(exist_ok=True)
        empty = cwd / "plugins"
        empty.mkdir(exist_ok=True)
        local = dict(env, DAWLAB_GUARD_TEST_DIR=str(cwd), DAWLAB_YABRIDGE_LIBDIR=str(cwd / "ref"),
                     HOME=str(cwd), XDG_CONFIG_HOME=str(cwd / "config"), XDG_CACHE_HOME=str(cwd / "cache"),
                     XDG_DATA_HOME=str(cwd / "data"), LV2_PATH=str(empty), LADSPA_PATH=str(empty))
        result = subprocess.run([binary, mode], cwd=cwd, env=local, timeout=40, stdout=subprocess.PIPE,
                                stderr=subprocess.STDOUT, text=True, encoding="utf-8", errors="replace")
        if result.returncode or (mode != "unit" and "[BridgeUnavailable] VST3 guard-test-id («Probe»)" not in result.stdout):
            raise RuntimeError(f"{mode} failed ({result.returncode})\n{result.stdout}")
        if mode == "unit":
            print(result.stdout.strip(), flush=True)

    run("unit")
    if not ardour:
        return
    run("seed")
    path = tmp / "engine/Voice/Voice.ardour"
    tree = ET.parse(path)
    route = tree.find("./Routes/Route[@name='Dub']")
    assert route is not None
    stub = ET.fromstring("""
    <Processor id="7654321" name="Probe" type="vst3" unique-id="guard-test-id" count="1" active="1">
      <ConfiguredInput><Channels type="audio" count="2"/></ConfiguredInput>
      <ConfiguredOutput><Channels type="audio" count="2"/></ConfiguredOutput>
      <VST3 custom="проверка">opaque-data</VST3>
    </Processor>""")
    route.insert(list(route).index(route.find("Processor[@type='amp']")), stub)
    tree.write(path, encoding="utf-8", xml_declaration=True)

    def canonical(node):
        return ET.canonicalize(ET.tostring(node, encoding="unicode"), strip_text=True)

    for _ in range(2):
        run("restore")
        saved = ET.parse(path).findall("./Routes/Route[@name='Dub']/Processor[@unique-id='guard-test-id']")
        assert len(saved) == 1 and canonical(saved[0]) == canonical(stub)
    print("PASS  Dummy direct load, Bridge log, two session opens and saves with UnknownProcessor XML intact")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--ardour", action="store_true")
    mode.add_argument("--sanitize", action="store_true", help="Standalone ASan + UBSan without leak detection")
    options = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="guard-test-") as directory:
        verify(Path(directory), options.ardour, options.sanitize)
