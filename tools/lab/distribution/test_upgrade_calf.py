#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Reject synthetic defects. Optionally compare a staged upgrade against a clean repeat."""
import argparse
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile
from unittest.mock import patch

SCRIPT = Path(__file__).resolve().with_name("upgrade_calf.py")
spec = importlib.util.spec_from_file_location("upgrade_calf", SCRIPT)
uc = importlib.util.module_from_spec(spec)
spec.loader.exec_module(uc)


def check(ok, message):
    if not ok:
        raise RuntimeError(message)


def rejects(func, *args):
    try:
        func(*args)
    except (ValueError, OSError):
        return
    raise RuntimeError(f"Invalid input accepted by {func.__name__}")


def synthetic(tmp):
    base, fixed, out = tmp / "base", tmp / "fixed", tmp / "new"

    def write(path, data):
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)
        return uc.file_info(path)

    uris = [f"urn:test:{i}" for i in range(52)]
    old = write(base / uc.MODULE, b"old")
    new = write(fixed / "LV2/calf.lv2/calf.so", b"new")
    ttl = write(base / uc.PREFIX / "manifest.ttl", b"uri")
    write(fixed / "LV2/calf.lv2/manifest.ttl", b"uri")
    source = write(fixed / "source/COPYING", b"license")
    data = dict(files=uc.inventory(base), bundles={uc.CALF: dict(plugins=uris)})
    base_sha = write(base / uc.LV2, json.dumps(data).encode())["sha256"]
    fix = dict(bundle="LV2/calf.lv2", files={"calf.so": new, "manifest.ttl": ttl},
               source={"COPYING": source}, original_sha256=old["sha256"], plugins=uris)
    report = fixed / uc.REPORT
    fix_sha = write(report, json.dumps(fix).encode())["sha256"]
    with patch.multiple(uc, BASE=base_sha, FIX=fix_sha, DSP=new["sha256"]):
        uc.inputs(base, fixed)
        for path in (base / "output", fixed / "output", base, fixed):
            rejects(uc.upgrade, base, fixed, path)
        out.symlink_to(tmp / "absent")
        rejects(uc.upgrade, base, fixed, out)
        check(out.is_symlink(), "Overwrote dangling output")
        out.unlink()
        for path in (base / uc.MODULE, fixed / "LV2/calf.lv2/calf.so", fixed / "source/COPYING", report):
            saved = path.read_bytes()
            path.write_bytes(b"x" * len(saved))
            rejects(uc.upgrade, base, fixed, out)
            check(not out.exists(), "Leaked partial output")
            path.write_bytes(saved)
        extra = fixed / "extra"
        extra.symlink_to(base)
        rejects(uc.inputs, base, fixed)
        extra.unlink()
        extra.hardlink_to(base / uc.MODULE)
        rejects(uc.inputs, base, fixed)
        extra.unlink()
        extra.write_bytes(b"undeclared")
        rejects(uc.inputs, base, fixed)
        extra.unlink()
        for changed in (dict(plugins=uris[:-1] + ["urn:different"]), dict(original_sha256="0" * 64)):
            with patch.object(uc, "FIX", write(report, json.dumps(fix | changed).encode())["sha256"]):
                rejects(uc.inputs, base, fixed)
        fix["files"]["manifest.ttl"] = write(fixed / "LV2/calf.lv2/manifest.ttl", b"changed")
        with patch.object(uc, "FIX", write(report, json.dumps(fix).encode())["sha256"]):
            rejects(uc.inputs, base, fixed)
    print("PASS synthetic revisions, files, origins, URI, links, collisions, cleanup")


def component(tmp, payload):
    assemble, audit = uc.local("assemble"), uc.local("audit")
    stage = assemble.Stage(tmp / "assembled")
    stage.root.mkdir()
    assemble.optional_files(stage, payload, None)
    check(not stage.links, "Unexpected staged links")
    auditor = audit.Auditor()
    fd = os.open(stage.root, os.O_RDONLY | os.O_DIRECTORY)
    try:
        auditor.visit(fd)
    finally:
        os.close(fd)
    auditor.lv2(True)
    check(not any(level == "error" for level, _, _ in auditor.issues), str(auditor.issues))
    check(auditor.stats["lv2_plugins"] == 267 and
          ("release", "lv2_publication_blocked", uc.LV2) in auditor.issues, "Audit mismatch")
    print("PASS assemble.optional_files, audit.lv2, publication still blocked")


def real(tmp, base, fixed, bundle, rebuild):
    before = [uc.inventory(d) for d in (base, fixed)]
    repeat = tmp / "Повтор 45"
    uc.upgrade(base, fixed, repeat)
    check(uc.inventory(repeat) == uc.inventory(bundle), "Repack was not reproducible")
    report = json.loads((repeat / uc.LV2).read_bytes())
    original = json.loads((base / uc.LV2).read_bytes())
    actual = uc.inventory(repeat)
    del actual[uc.LV2]
    check(actual == report["files"] and report["upgrade"]["origins"].keys() == actual.keys(), "Inventory")
    changed = {k for k, v in original["files"].items() if actual[k] != v}
    check(changed == {uc.MODULE, uc.NOTICE}, "Unexpected changes")
    check(all(k.startswith(uc.RECIPE) for k in actual.keys() - original["files"].keys()), "Extra payload")
    for path, origin in report["upgrade"]["origins"].items():
        source, key = origin.split("/", 1)
        if source in ("base", "candidate"):
            check(actual[path] == before[int(source == "candidate")][key], "Incorrect origin: " + path)
        elif source == "spdx":
            check(actual[path]["sha256"] == uc.CC_SHA, "SPDX text")
        else:
            check(source == "generated" and key == SCRIPT.name, "Unknown origin")
    for name, pack in original["bundles"].items():
        updated = report["bundles"][name]
        check(updated == pack if name != uc.CALF else updated["plugins"] == pack["plugins"], name)
    info = report["bundles"][uc.CALF]
    check(not info["mtree_verified"] and info["source_included"] and not info["materialized_links"] and
          not report["publication_ready"] and not info["resources"]["compiled_soundfonts"], "Stale metadata")
    for path in info["notices"] + info["license_documents"]:
        check(uc.LICENSE + path in actual, "Absent notice: " + path)
    component(tmp, repeat)
    with tarfile.open(repeat / info["source"], "r:gz") as archive:
        archive.extractall(tmp, filter="data")
    check(uc.inventory(tmp / "source") == {k.removeprefix("source/"): v for k, v in info["source_members"].items()},
          "Source hashes")
    command = [sys.executable, "-IB", tmp / "source" / SCRIPT.name, "rebuild-dsp", "--out", tmp / "dsp"]
    env = dict(PATH="/usr/bin:/bin", LC_ALL="C.UTF-8", HOME=str(tmp))
    if rebuild:
        subprocess.run(command, cwd=tmp, env=env, check=True, timeout=600)
        check((tmp / "dsp/calf.so").read_bytes() == (bundle / uc.MODULE).read_bytes(), "Rebuilt DSP mismatch")
        print("PASS standalone rebuild, identical DSP")
    (tmp / "source/calf_resources.patch").write_bytes(b"tampered")
    reject = subprocess.run(command[:-1] + [tmp / "invalid"], cwd=tmp, env=env, capture_output=True, timeout=10)
    check(reject.returncode and b"Modified source" in reject.stderr and not (tmp / "invalid").exists(),
          "Rebuild accepted tampered sources")
    check(before == [uc.inventory(d) for d in (base, fixed)], "Modified an input")
    print(f"PASS {len(actual)} files, reproducible source archive, manifest, origins and licenses")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("--base", "--fixed", "--bundle"):
        parser.add_argument(name, type=Path)
    parser.add_argument("--rebuild", action="store_true")
    args = parser.parse_args()
    paths = args.base, args.fixed, args.bundle
    if (args.rebuild or any(paths)) and not all(paths):
        parser.error("Provide --base, --fixed and --bundle together")
    with tempfile.TemporaryDirectory(prefix="test-calf-upgrade-") as work:
        synthetic(Path(work) / "synthetic")
        if all(paths):
            real(Path(work), *paths, args.rebuild)


if __name__ == "__main__":
    main()
