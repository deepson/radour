#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Build the bundled Linux Suil library twice, compare ELF files and probe relocation."""
import argparse
from collections import Counter
import hashlib
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import stat
import subprocess
import sys
import tempfile

import build_env
import path_report


HERE = Path(__file__).resolve().parent
SOURCES = HERE.parents[2] / "libs/tk/suil"
LIB = "libsuil.so.0.10.8"
SONAME = "libsuil.so.0"
WRAPPER = "libsuil_x11_in_gtk2.so"
FILES = ("host.c", "instance.c", "dylib.h", "suil_config.h", "suil_internal.h", "suil/suil.h")
FLAGS = ["-std=c99", "-O3", "-fomit-frame-pointer", "-ffast-math", "-fno-finite-math-only",
         "-D_POSIX_C_SOURCE=200809L", "-DNDEBUG", "-fPIC", "-fvisibility=hidden",
         "-DSUIL_SHARED", "-DSUIL_INTERNAL", "-DSUIL_WITH_X11_IN_GTK2",
         '-DSUIL_DIR_SEP="/"', '-DSUIL_MODULE_PREFIX="lib"', '-DSUIL_MODULE_EXT=".so"']


def environment(root):
    return dict(PATH="/usr/bin:/bin", LC_ALL="C.UTF-8", HOME=str(root), TMPDIR=str(root),
                SOURCE_DATE_EPOCH="0", TZ="UTC")


def run(args, cwd, env):
    return subprocess.run(args, cwd=cwd, env=env, check=True, stdout=subprocess.PIPE).stdout


def build_variants(root, debug):
    """Use identical input bytes in distinct source, object and install paths."""
    src, build = root / "sources", root / "build"
    build.mkdir(parents=True)
    (src / "suil").mkdir(parents=True)
    for name in FILES:
        shutil.copyfile(SOURCES / name, src / name)
    env = environment(root)
    env.update(build_env.overlay(src, env, build=build, cargo_home=root / "cargo"))
    flags = [*FLAGS, *shlex.split(env["CFLAGS"]), "-I", src]
    if debug:
        flags.append("-g")
    variants = {}
    for kind, module in (("absolute", root / "lib/ardour9"), ("portable", "$ORIGIN")):
        dest = build / kind
        dest.mkdir()
        define = "-DSUIL_MODULE_DIR=" + json.dumps(str(module), ensure_ascii=False)
        objects = []
        for unit in ("host", "instance"):
            obj = dest / (unit + ".o")
            run(["cc", *flags, define, "-c", src / (unit + ".c"), "-o", obj], build, env)
            objects.append(obj)
        run(["cc", "-shared", f"-Wl,-soname,{SONAME}", "-o", dest / LIB, *objects,
             "-lm", "-ldl"], build, env)
        variants[kind] = dest / LIB
    return variants


def probe(root, library):
    """Only execute this checkout's tiny probe and freshly built code, never the reference."""
    env = environment(root)
    moved = root / "Перенос комплекта" / "lib/ardour9"
    moved.parent.mkdir(parents=True)
    bundle = root / "assembled"
    bundle.mkdir()
    shutil.copyfile(library, bundle / LIB)
    (bundle / SONAME).symlink_to(LIB)
    fixture = HERE / "test_repro_build_probe.c"
    binary = root / "probe"
    run(["cc", *FLAGS, '-DSUIL_MODULE_DIR="$ORIGIN"', "-DPROBE_WRAPPER", "-shared",
         "-I", SOURCES, fixture, "-o", bundle / WRAPPER], root, env)
    run(["cc", "-std=c99", "-rdynamic", "-I", SOURCES, fixture, bundle / LIB,
         "-ldl", "-o", binary], root, env)
    bundle.rename(moved)
    env["LD_LIBRARY_PATH"] = str(moved)

    def invoke(override=None):
        config = env if override is None else dict(env, SUIL_MODULE_DIR=str(override))
        proc = subprocess.run([binary, moved / LIB], cwd=root, env=config, stderr=subprocess.PIPE)
        if proc.returncode == 3 and b"Failed to open module" in proc.stderr:
            return "module_missing"
        return "loaded" if proc.returncode == 0 else "probe_error"

    result = {"adjacent": invoke(), "bad_override": invoke(root / "absent")}
    alternate = root / "другой каталог"
    alternate.mkdir()
    (moved / WRAPPER).rename(alternate / WRAPPER)
    result.update(missing=invoke(), explicit=invoke(alternate))
    return result


def metadata(file, root):
    """Use only the system ELF reader. Exclude addresses/sizes from symbol comparisons."""
    text = run(["readelf", "-W", "-S", "-d", "--dyn-syms", file], root, environment(root))
    text = text.decode("utf-8", errors="replace")
    sections = {}
    for name, kind, offset, size in re.findall(
            r"^\s*\[\s*\d+\]\s+(\.[a-zA-Z0-9._-]+)\s+(\S+)\s+\w+\s+(\w+)\s+(\w+)",
            text, re.M):
        if kind != "NOBITS":
            sections[name] = (int(offset, 16), int(size, 16))
    symbols = {"imports": [], "exports": []}
    for line in text.splitlines():
        fields = line.split()
        if len(fields) >= 8 and fields[0].endswith(":") and fields[4] in ("GLOBAL", "WEAK"):
            category = "imports" if fields[6] == "UND" else "exports"
            symbols[category].append((*fields[3:6], fields[7]))
    if ".rodata" not in sections or not symbols["exports"]:
        raise ValueError("Missing .rodata or exported symbols")
    interface = {key: sorted(value) for key, value in symbols.items()}
    for tag in ("NEEDED", "SONAME"):
        interface[tag] = re.findall(r"\(" + tag + r"\).*?\[(.*?)\]", text)
    return sections, interface


def examine(file, root):
    if not stat.S_ISREG(file.lstat().st_mode):
        raise ValueError("Expected a physical shared library")
    data = file.read_bytes()
    if data[:4] != b"\x7fELF":
        raise ValueError("Not an ELF file")
    sections, interface = metadata(file, root)
    groups, notes = path_report.inspect(data, [os.fsencode(root)])
    if "invalid_elf" in notes:
        raise ValueError("Invalid ELF metadata")
    summary = dict(sha256=hashlib.sha256(data).hexdigest(), bytes=len(data),
                   soname_ok=interface["SONAME"] == [SONAME], exports=len(interface["exports"]),
                   matches=groups, notes=notes)
    return dict(data=data, sections=sections, interface=interface, summary=summary)


def literals(item):
    # Compare NUL-delimited fragments including duplicates, ignoring padding.
    start, size = item["sections"][".rodata"]
    return Counter(part for part in item["data"][start:start + size].split(b"\0") if part)


def literal_delta(left, right):
    a, b = literals(left), literals(right)
    removed, added = a - b, b - a
    return dict(removed=sum(removed.values()), added=sum(added.values()),
                removed_module_dirs=sum(n for s, n in removed.items() if s.endswith(b"/lib/ardour9")),
                added_origin=added[b"$ORIGIN"])


def compare(left, right):
    delta = {}
    for name in sorted(left["sections"].keys() | right["sections"].keys()):
        content = []
        for item in (left, right):
            if name in item["sections"]:
                offset, size = item["sections"][name]
                content.append(item["data"][offset:offset + size])
            else:
                content.append(None)
        if content[0] != content[1]:
            delta[name] = [len(c) if c is not None else None for c in content]
    a, b = left["data"], right["data"]
    changed = [key for key, value in left["interface"].items() if right["interface"][key] != value]
    return dict(identical=a == b, changed_sections=delta, interface_changes=changed,
                rodata_fragments=literal_delta(left, right),
                first_difference=next((i for i, pair in enumerate(zip(a, b)) if pair[0] != pair[1]),
                                      None if a == b else min(len(a), len(b))))


def investigate(root, studio, debug):
    if any(c in str(root) for c in ":;"):
        raise ValueError("Temporary root contains a loader path separator")
    builds = [build_variants(root / "home" / name, debug) for name in ("А", "Вторая сборка")]
    result = dict(component=LIB, debug=debug, compiler=run(
        ["cc", "-dumpfullversion"], root, environment(root)).decode().strip())
    failures = []
    absolute = None
    for kind in ("absolute", "portable"):
        left, right = [examine(build[kind], root) for build in builds]
        delta = compare(left, right)
        pair = [left["summary"], right["summary"]]
        result[kind] = dict(artifacts=pair, comparison=delta)
        if not all(item["soname_ok"] for item in pair):
            failures.append("wrong_soname")
        if kind == "absolute":
            absolute = left
            if delta["identical"] or not all(
                    any(g["cause"] == "module_dir" and g["rule"] == "home_reference"
                        for g in item["matches"]) for item in pair):
                failures.append("absolute_control_not_detected")
        else:
            portable = left
            if not delta["identical"] or any(item["matches"] for item in pair):
                failures.append("portable_mismatch_or_path")
            change = compare(absolute, portable)
            result["control_versus_portable"] = change
            if (change["interface_changes"] or change["rodata_fragments"] !=
                    dict(removed=1, added=1, removed_module_dirs=1, added_origin=1)):
                failures.append("unexpected_module_change")
            objects = result[kind]["objects_identical"] = {}
            for obj in ("host.o", "instance.o"):
                a, b = [v[kind].with_name(obj).read_bytes() for v in builds]
                objects[obj] = a == b
                if not objects[obj]:
                    failures.append("object_mismatch:" + obj)
    if studio is not None:
        directory = studio.resolve(strict=True)
        for name in ("lib", "ardour9"):
            directory /= name
            if not stat.S_ISDIR(directory.lstat().st_mode):
                raise ValueError("Expected physical lib/ardour9 directories")
        ref = examine(directory / LIB, root)
        delta = compare(ref, portable)
        result["reference"] = dict(artifact=ref["summary"], versus_portable=delta)
        if delta["interface_changes"]:
            failures.append("reference_dynamic_interface_changed")
    result["probe"] = probe(root, builds[0]["portable"])
    if result["probe"] != dict(adjacent="loaded", bad_override="module_missing",
                               missing="module_missing", explicit="loaded"):
        failures.append("relocation_probe")
    result["failures"] = failures
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--studio", type=Path, help="optionally compare against an assembled studio (read only)")
    parser.add_argument("--debug", action="store_true", help="also emit DWARF in both variants")
    args = parser.parse_args()
    try:
        with tempfile.TemporaryDirectory(prefix="lab-suil-") as work:
            result = investigate(Path(work).resolve(), args.studio, args.debug)
    except (OSError, ValueError, RuntimeError, subprocess.CalledProcessError) as error:
        parser.exit(2, f"Reproducibility check failed: {error}\n")
    print(json.dumps(result, indent=2, sort_keys=True))
    return int(bool(result["failures"]))


if __name__ == "__main__":
    sys.exit(main())
