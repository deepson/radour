#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Build a standalone optional EQ10Q Stereo UI overlay, without copying any DSP."""
import argparse
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import subprocess as sp
import sys
import tarfile
import tempfile

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import test_peer as base

BUNDLE = "dawlab-eq10q-ui.lv2"
URI = "http://eq10q.sourceforge.net/eq/eq10qs"


def controls(bank, tmp):
    ttl = bank / "eq10qs.ttl"
    base.require(base.sha(ttl) == "34940fa43eb9f4f9bb6e022a0b5f4c3c33fc01d78223bb1a35cf638a9e40550e",
                 "Unexpected stereo port layout")
    rows = []
    for block in re.findall(r"\[([^\[\]]+)\]", ttl.read_text()):
        if "lv2:ControlPort" not in block or "lv2:InputPort" not in block:
            continue

        def value(key):
            match = re.search("lv2:" + key + r"\s+([0-9.\-]+)", block)
            base.require(match, f"Missing {key}")
            return match.group(1)

        symbol, = re.findall(r'lv2:symbol\s+"([a-zA-Z0-9_]+)"', block)
        discrete = "true" if "lv2:integer" in block or "lv2:toggled" in block else "false"
        rows.append(f'{{{value("index")}, "{symbol}", {value("minimum")}, {value("maximum")}, '
                    f'{value("default")}, {discrete}}}')
    base.require(len(rows) == 54, "Incomplete port metadata")
    (tmp / "eq_ports.inc").write_text("constexpr Port ports[] = {\n" + ",\n".join(rows) + "\n};\n")


def compile_overlay(tmp, bank, gui, dest):
    controls(bank, tmp)
    env = base.environment(tmp)
    dest.mkdir(parents=True)
    flags = ["g++", "-std=c++17", "-O2", "-Wall", "-Wextra", "-Werror", "-fvisibility=hidden",
             "-Wno-deprecated-declarations", "-I", tmp, "-I", HERE.parents[2] / "gtk2_ardour",
             "-Wl,-z,now,-z,relro,-z,defs"]
    gtk = sp.check_output(["pkg-config", "--cflags", "--libs", "gtk+-2.0", "lv2"], env=env, text=True)
    sp.run([*flags, "-shared", "-fPIC", HERE / "external.cc", "-o", dest / "eq10q-external.so", "-ldl"],
           check=True, env=env, cwd=tmp, timeout=60)
    sp.run([*flags, HERE / "worker.cc", "-o", dest / "eq10q-peer", *shlex.split(gtk), "-ldl"],
           check=True, env=env, cwd=tmp, timeout=60)
    shutil.copyfile(HERE / "manifest.ttl", dest / "manifest.ttl")
    shutil.copytree(gui, dest / "gui", ignore=shutil.ignore_patterns("*.xcf"))


def build(kit, local, archive, output):
    base.require(not output.exists() and not output.is_symlink() and
                 not output.resolve().is_relative_to(kit), "Use a new directory outside the package")
    bank = base.package(kit)
    base.require(not any(c in str(output.resolve()) for c in ":;\n"), "Invalid LV2 search path")
    with tempfile.TemporaryDirectory(prefix="eq-overlay-", dir="/tmp") as work:
        tmp = Path(work)
        gui = base.build_ui(tmp, archive, local)
        stage = tmp / "overlay"
        dest = stage / "lv2" / BUNDLE
        compile_overlay(tmp, bank, gui, dest)
        shutil.copyfile(tmp / "eq10q-eq10q/COPYING", stage / "EQ10Q-COPYING")
        shutil.copyfile(local / "gtkmm/usr/share/doc/libgtkmm-2.4-1t64/copyright", stage / "GTKmm-copyright")
        files = {str(f.relative_to(stage)): base.sha(f) for f in sorted(stage.rglob("*")) if f.is_file()}
        data = dict(schema=1, plugin=URI, dsp=base.sha(bank / "eq10qs.so"), source=base.SOURCE, files=files)
        (stage / "overlay.json").write_text(json.dumps(data, sort_keys=True, indent=2) + "\n")
        shutil.copytree(stage, output)


def verify(kit, output):
    bank = base.package(kit)
    base.require(not any(c in str(output) for c in ":;\n"), "Invalid LV2 search path")
    metadata = output / "overlay.json"
    base.require(not metadata.is_symlink() and metadata.is_file(), "Missing overlay metadata")
    data = json.loads(metadata.read_text())
    base.require(data["schema"] == 1 and data["source"] == base.SOURCE and
                 data["plugin"] == URI and data["dsp"] == base.sha(bank / "eq10qs.so"), "Wrong source or DSP")
    for f in output.rglob("*"):
        base.require(not f.is_symlink() and (f.is_file() or f.is_dir()), "Unexpected link or device")
    actual = {str(f.relative_to(output)): base.sha(f) for f in output.rglob("*")
              if f.is_file() and f != metadata}
    base.require(actual == data["files"], "Changed UI overlay")
    dest = output / "lv2" / BUNDLE
    base.require(base.sha(dest / "manifest.ttl") == base.sha(HERE / "manifest.ttl") and
                 os.access(dest / "eq10q-peer", os.X_OK) and (dest / "eq10q-external.so").is_file() and
                 (dest / "gui/eq10q_gui.so").is_file(), "Invalid overlay")
    for name, digest in base.GTKMM.items():
        base.require(base.sha(dest / "gui/private" / name) == digest, f"Unexpected {name}")
    return output / "lv2"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("kit", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--local", type=Path)
    parser.add_argument("--source", type=Path)
    parser.add_argument("--verify", action="store_true")
    args = parser.parse_args()
    kit = args.kit.resolve(strict=True)
    if not args.verify:
        if not (args.source and args.local):
            parser.error("build needs --local and --source")
        build(kit, args.local.resolve(strict=True), args.source, args.output)
    print(verify(kit, args.output.resolve(strict=True)))


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, RuntimeError, TypeError, KeyError, tarfile.TarError, sp.SubprocessError) as error:
        print(f"EQ10Q overlay: {error}", file=sys.stderr)
        sys.exit(2)
