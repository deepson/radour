#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Build both sets, relocate, verify every file, then probe without system LV2."""
import hashlib
import importlib.util
import json
from pathlib import Path
import shlex
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
SCRIPT = HERE / "bundle_lv2.py"
spec = importlib.util.spec_from_file_location("builder", SCRIPT)
builder = importlib.util.module_from_spec(spec)
sys.dont_write_bytecode = True
spec.loader.exec_module(builder)


def check(ok, message):
    if not ok:
        raise RuntimeError(message)


def rejects(function, *args):
    try:
        function(*args)
    except (ValueError, FileNotFoundError):
        return
    raise RuntimeError(f"Accepted invalid input to {function.__name__}")


def negative_cases(temp):
    src = temp / "invalid.lv2"
    src.mkdir()
    manifest = src / "manifest.ttl"
    manifest.write_text("rdfs:seeAlso <missing.ttl> .")
    rejects(builder.metadata, src)
    outside = temp / "outside.so"
    outside.write_bytes(b"fixture")
    manifest.write_text("lv2:binary <../outside.so> .")
    rejects(builder.metadata, src)
    (src / "link.so").symlink_to(outside)
    rejects(builder.copy_files, src, temp / "escaped", {})
    (src / "link.so").unlink()
    rejects(builder.copy_files, src, temp / "changed", {manifest: "0" * 64})


def audit(folder, selection):
    report_path = folder / "share/dawlab/lv2.json"
    report = json.loads(report_path.read_text())
    check(not report["publication_ready"] and report["publication_blockers"], "unsafe release flag")
    check(report["set"] == selection, "wrong set")
    check((report_path.parent / "licenses/NOTICE.txt").is_file(), "missing notices index")
    expected = {"lsp-plugins.lv2"}
    if selection == "extended":
        expected |= {name for name in ("calf.lv2", "sapistaEQv2.lv2") if (builder.LV2 / name).is_dir()}
    check(set(report["bundles"]) == expected, "wrong package selection")
    seen = set()
    for path in folder.rglob("*"):
        check(not path.is_symlink(), f"remaining link: {path}")
        if path.is_file() and path != report_path:
            name = path.relative_to(folder).as_posix()
            check(name.startswith(("lib/lv2/", "share/dawlab/licenses/")), name)
            expected_file = report["files"][name]
            check(path.stat().st_size == expected_file["size"], name)
            check(hashlib.sha256(path.read_bytes()).hexdigest() == expected_file["sha256"], name)
            seen.add(name)
    check(seen == set(report["files"]), "inventory mismatch")
    for name, info in report["bundles"].items():
        installed = builder.LV2 / name
        packed = folder / "lib/lv2" / name
        for path in installed.rglob("*"):
            if not path.is_file():
                continue
            relative = str(path.relative_to(installed))
            target = packed / relative
            if relative in info.get("ttl_edits", {}):
                check("guiext:ui " not in target.read_text(), "dangling EQ10Q UI")
            else:
                check(target.read_bytes() == path.read_bytes(), str(target))
        if name == "calf.lv2":
            check(info["presets"], "missing presets")
            data = folder / info["resources"]["data"]
            for original in builder.CALF_DATA.rglob("*"):
                if original.is_file():
                    target = data / original.relative_to(builder.CALF_DATA)
                    if original.name == "gtk.rc":
                        check('pixmap_path "/usr/' not in target.read_text(), str(target))
                    else:
                        check(target.read_bytes() == original.read_bytes(), str(target))
            check(len(info["resources"]["compiled_soundfonts"]) == 7, "unexpected Calf soundfonts")
    return report


def probe(env, executable, folder, report, vinyl=False):
    ui_count = sum(len(paths) for b in report["bundles"].values() for paths in b["interfaces"].values())
    args = ["bwrap", "--unshare-all", "--die-with-parent", "--clearenv",
            "--ro-bind", "/usr/lib", "/usr/lib", "--symlink", "usr/lib", "/lib",
            "--symlink", "usr/lib", "/lib64", "--tmpfs", "/usr/lib/lv2",
            "--tmpfs", "/tmp", "--dev", "/dev", "--proc", "/proc",
            "--setenv", "HOME", "/tmp", "--setenv", "LV2_PATH", "/package/lib/lv2",
            "--setenv", "OMP_NUM_THREADS", "1",
            "--ro-bind", executable, "/probe", "--ro-bind", folder, "/package"]
    if Path("/usr/lib/calf").is_dir():
        args += ["--tmpfs", "/usr/lib/calf"]
    if vinyl:
        data = report["bundles"]["calf.lv2"]["resources"]
        args += ["--ro-bind", folder / data["data"], "/usr/share/calf"]
    args += ["/probe", str(report["plugins"]), str(ui_count)]
    if vinyl:
        args.append("--vinyl")
    subprocess.run(args, check=True, env=env, timeout=60)


def test(temp):
    env = {"HOME": str(temp), "TMPDIR": str(temp), "LC_ALL": "C.UTF-8", "PATH": "/usr/bin:/bin",
           "LV2_PATH": "/usr/lib/lv2"}  # intentionally wrong: the builder must override it
    negative_cases(temp)
    flags = shlex.split(subprocess.check_output(["pkg-config", "--cflags", "--libs", "lilv-0", "lv2"],
                                                text=True, env=env))
    binary = temp / "probe"
    subprocess.run(["c++", "-std=c++17", "-O1", "-Wall", "-Wextra", "-Werror",
                    HERE / "test_bundle_lv2.cc", *flags, "-ldl", "-o", binary], check=True, env=env)
    lsp = None
    for selection in ("core", "extended"):
        original = temp / ("Тест LV2 " + selection)
        args = [sys.executable, "-IB", SCRIPT, "--set", selection, "--out", original]
        subprocess.run(args, env=env, check=True)
        existing = original / "share/dawlab/lv2.json"
        saved = existing.read_bytes()
        duplicate = subprocess.run(args, env=env, capture_output=True)
        check(duplicate.returncode and existing.read_bytes() == saved, "existing output was touched")
        folder = original.rename(temp / selection)
        report = audit(folder, selection)
        same_files = {path: meta for path, meta in report["files"].items()
                      if path.startswith("lib/lv2/lsp-plugins.lv2/")}
        if lsp is not None:
            check(same_files == lsp, "different LSP files between sets")
        lsp = same_files
        probe(env, binary, folder, report)
        if "calf.lv2" in report["bundles"]:
            probe(env, binary, folder, report, vinyl=True)
    print("PASS both sets, no host plugin directories, integrity, resources, local DSP and UI descriptors")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="lv2-stage-") as directory:
        test(Path(directory))
