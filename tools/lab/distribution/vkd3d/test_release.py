#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Static integration tests. No Wine prefix, helper execution, DLL loading or network."""
import argparse
import json
from pathlib import Path, PurePosixPath
import subprocess as sp
import sys
import tarfile
import tempfile
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import upgrade
import prepare as p
from prepare import NAME, SOURCE, bundle as b, require, vst
import installer


def check_sources(runtime):
    docs = runtime / b.DATA
    source = docs / "sources" / NAME / SOURCE
    licenses = docs / "notices" / NAME / "LICENSES"
    evidence = json.loads((licenses / "provenance.json").read_bytes())
    require(all(evidence[k] == v for k, v in p.REVIEW.items()), "Changed provenance")
    require(b.digest(source) == evidence["source"][SOURCE], "Changed source")
    modules = p.REVIEW["sources"]
    folders = {PurePosixPath(m["path"]): m for m in modules.values()}
    trees = {folder: p.links(modules, folder) for folder in folders}
    with tarfile.open(source, "r|gz") as archive:
        for entry in archive:
            path = b.clean(entry.name).relative_to(p.ROOT)
            folder = next(d for d in path.parents if d in folders)
            rel = path.relative_to(folder)
            require(entry.isfile() and rel not in trees[folder], "Unexpected source entry")
            data = archive.extractfile(entry).read()
            mode = b"100755" if entry.mode & 0o111 else b"100644"
            trees[folder][rel] = mode, p.git_object(b"blob", data)
            if path.name.startswith(("LICENSE", "COPYING", "NOTICE", "AUTHORS")) or "LICENSES" in path.parts:
                notice = licenses / folders[folder]["archive"].removesuffix(".src.tar.gz") / rel
                require(notice.read_bytes() == data, "Wrong notice")
    for folder, mod in folders.items():
        require(p.git_tree(trees[folder]) == mod["tree"], f"Wrong source in final tar: {folder}")
    print("PASS all nine Git trees reconstructed from packaged sources, license files verified")


def check_selection(runtime, tmp):
    def inspect(path):
        return sp.check_output(["objdump", "-p", path], env=b.ENV, text=True, timeout=15)

    require(not vst.dlls(runtime, False, False), "Graphics enabled without request")
    dll = vst.dlls(runtime, False, True)
    require(set(dll) == {"dxgi", "d3d12", "d3d12core"}, "Wrong Vulkan selection")
    require(set(vst.dlls(runtime, True, True)) == set(vst.DXVK + vst.VKD3D), "Combined selection")
    require(set(dll["d3d12"].parent.parent.rglob("*.dll")) == {dll["d3d12"], dll["d3d12core"]},
            "Unexpected DLLs")
    for name in ("d3d12", "d3d12core"):
        require(b.digest(dll[name]) == p.REVIEW["x64"][name + ".dll"], "Wrong release DLL")
    core = inspect(dll["d3d12core"])
    require("D3D12CreateDevice" in inspect(dll["d3d12"]) and "D3D12GetInterface" in core
            and "DLL Name: dxgi.dll" in core and "CreateDXGIFactory1" in core
            and "CreateDXGIFactory1" in inspect(dll["dxgi"]), "Unexpected DXGI import/export")
    # Inspect the request the installer would send. There is deliberately no helper to execute.
    wine = runtime / "runtime/wine/bin/wine"
    prefix = tmp / "absent"
    result = dict(wine=str(wine), prefix=str(prefix), dlls={k: b.digest(v) for k, v in dll.items()})
    with patch.object(installer, "executable", side_effect=lambda path: path), \
         patch.object(installer.subprocess, "run", return_value=sp.CompletedProcess([], 0, json.dumps(result))) as run:
        selected = installer.managed_runtime(runtime, wine, prefix, True, False, True)
        require(selected == result["dlls"] and run.call_count == 1, "Installer selection")
        cmd = run.call_args.args[0]
        require("prepare" in cmd and "--vkd3d" in cmd and "--dxvk" not in cmd, "Wrong installer flags")
    require(not prefix.exists(), "Unexpected prefix")
    print("PASS x64 exports, DXGI, no implicit activation and mock installer request")


def reject(call):
    try:
        call()
    except ValueError:
        return
    raise AssertionError("Invalid input accepted")


def check_rejections(archives, tmp):
    asset = p.REVIEW["asset"]
    (tmp / "v3.2.json").write_bytes((archives / "v3.2.json").read_bytes())
    (tmp / asset["name"]).write_bytes(b"truncated")
    reject(lambda: p.binaries(tmp, tmp / "damaged"))
    info = json.loads((tmp / "v3.2.json").read_bytes())
    info["assets"] = []
    (tmp / "v3.2.json").write_text(json.dumps(info))
    reject(lambda: p.binaries(tmp, tmp / "bad-index"))
    require(not (tmp / "bad-index").exists() and not (tmp / "damaged").exists(), "Partial files")
    digest = asset["digest"].removeprefix("sha256:")
    link = tmp / "archive-link"
    link.symlink_to(archives / asset["name"])
    reject(lambda: p.checked(link, digest))
    reject(lambda: p.publish(tmp, lambda stage: None))
    print("PASS corrupt archive, release mismatch, input symlink and overwrite refused")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ("base", "archives", "runtime"):
        parser.add_argument("--" + key, type=lambda s: Path(s).resolve(strict=True), required=True)
    args = parser.parse_args()
    require(b.digest(args.base / b.MANIFEST) == upgrade.BASE, "Unexpected base")
    before = b.verify(args.base, partial=True)
    after = b.verify(args.runtime, partial=True)
    require(after == dict(before, missing=[]), "Lost publication blockers")
    original, built = (json.loads((root / b.MANIFEST).read_bytes()) for root in (args.base, args.runtime))
    for name, info in original["components"].items():
        require(built["components"][name] == info, "Changed package metadata")
    for path, info in original["files"].items():
        if path not in ("share/dawlab/sources/SOURCES.json", "share/dawlab/notices/NOTICE.txt"):
            require(built["files"][path] == info, "Changed base file")
        require(not (args.base / path).samefile(args.runtime / path), "Shared inode")
    print("PASS inventory, independent copy and publication blockers")
    check_sources(args.runtime)
    with tempfile.TemporaryDirectory(dir=args.archives, prefix=".test-") as work:
        check_selection(args.runtime, Path(work))
        check_rejections(args.archives, Path(work))


if __name__ == "__main__":
    main()
