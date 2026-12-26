#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Extend a new copy of the reviewed windows-1 runtime, preserving all other package metadata."""
import argparse
import json
from pathlib import Path
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import prepare as p
from prepare import NAME, SOURCE, VERSION, bundle as b, require, vst

BASE = "7b85b48f2b2287658f14b398c4c7db78149653784d9fab4a4401564417d07ae0"


def save(path, data):
    b.write(path, json.dumps(data, sort_keys=True, indent=2, ensure_ascii=False) + "\n")


def merge(base, prepared, root):
    require(b.digest(base / b.MANIFEST) == BASE, "Expected the reviewed windows-1 runtime")
    old_status = b.verify(base, partial=True)
    data = json.loads((base / b.MANIFEST).read_bytes())
    # Only the verified inventory, without links or any extra files alongside it.
    for rel in data["files"]:
        b.copy_file(base / rel, root / rel, base)
    require(b.inventory(root) == data["files"], "Changed base runtime")
    docs = root / b.DATA
    target = root / "runtime" / NAME
    meta = b.local(NAME, prepared / NAME, VERSION, target, docs / "notices" / NAME)
    b.material(prepared / SOURCE, docs / "sources" / NAME, True)
    source = b.DATA / "sources" / NAME / SOURCE
    asset = p.REVIEW["asset"]
    meta.update(b.analyze(NAME, target, VERSION))
    meta.update(path="runtime/" + NAME, origin="github-release", archive=asset["name"],
                archive_sha256=asset["digest"].removeprefix("sha256:"),
                licenses=["LGPL-2.1-or-later"], dependencies=["DXVK >= 2.1 (dxgi.dll)"])
    data["components"][NAME] = meta
    index = docs / "sources/SOURCES.json"
    sources = json.loads(index.read_bytes())
    sources[NAME] = dict(package=NAME, version=VERSION, upstream=meta["upstream"], archive=str(source))
    save(index, sources)
    report = b.status(root, data["components"])
    require(report == dict(old_status, missing=[]), "Unexpected change to runtime requirements")
    notice = docs / "notices/NOTICE.txt"
    part = (f"{NAME} / {NAME} {VERSION} (x64)\n{meta['upstream']}\n"
            f"LGPL-2.1-or-later. See notices/{NAME}/LICENSES/ and {source}.\n\n")
    prior = json.dumps(old_status, sort_keys=True)
    text = notice.read_text()
    require(text.count(prior) == 1, "Unexpected base notice")
    b.write(notice, text.replace(prior, part + json.dumps(report, sort_keys=True)))
    data.update(report, files=b.inventory(root))
    save(root / b.MANIFEST, data)
    b.write(root / b.CHECKSUM, b.digest(root / b.MANIFEST) + "  runtime.json\n")
    require(set(vst.dlls(root, False, True)) == {"dxgi", "d3d12", "d3d12core"}, "Wrong VKD3D selection")
    require(set(vst.dlls(root, True, True)) == set(vst.DXVK + vst.VKD3D), "Wrong combined selection")
    return b.verify(root, partial=True)


def upgrade(base, archives, dest):
    require(not dest.resolve().is_relative_to(base), "Output inside base runtime")
    require(not dest.exists() and not dest.is_symlink(), "Use a new output directory")
    with tempfile.TemporaryDirectory(prefix=".vkd3d-input-", dir=dest.parent) as tmp:
        prepared = Path(tmp)
        p.prepare(archives, prepared)
        return p.publish(dest, lambda stage: merge(base, prepared, stage))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--archives", type=Path, required=True)
    parser.add_argument("--base", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    print(json.dumps(upgrade(args.base.resolve(strict=True), args.archives.resolve(strict=True), args.out),
                     sort_keys=True))
