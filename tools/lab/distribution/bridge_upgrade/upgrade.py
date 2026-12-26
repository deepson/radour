#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Build a new local x86-64 bridge candidate offline. Never launch the payload."""
import argparse
import hashlib
import io
import json
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile
import zipfile

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
import bundle_wine as b
from bundle_wine import require
import windows_vst as vst
from vkd3d.prepare import git_object, git_tree

BASE = "7ab9dc8eca0d7cb5cb3cbfacec2b2a8918876ae35d0a00a05950341cfb732f8a"
REVIEW = "aa9f0413c9e0d29057e3e9cfbc9c62c7510fc336d2e24a75d6ab288224d8dc65"
TARGET = "9bf4244c3984621a8a4f5c7221b40be13808ee2c63f2542e0f3c18826427cec8"
TREE = "568604316060cd2f62c62658196dd1d7cd8e4906"
NAME = "yabridge"
PREFIX = "runtime/yabridge/"
BUILD = b.DATA / "notices/yabridge/BUILD.json"
REQUIRED = b.BRIDGES | {"yabridge-host.exe", "yabridge-host.exe.so", "yabridgectl"}
ENTRY_POINTS = {"vst2": {"main", "VSTPluginMain"},
                "vst3": {"ModuleEntry", "ModuleExit", "GetPluginFactory"},
                "clap": {"clap_entry"}}
VERSIONED = {f"libyabridge-{kind}.so" for kind in ENTRY_POINTS} | {"yabridge-host.exe.so"}


def sha(payload):
    return hashlib.sha256(payload).hexdigest()


def read_checked(path, size, digest):
    require(not path.is_symlink() and path.is_file() and path.stat().st_size == size,
            f"Missing or invalid input: {path.name}")
    with path.open("rb") as stream:
        raw = stream.read(size + 1)
    require(len(raw) == size and sha(raw) == digest, f"SHA-256 mismatch: {path.name}")
    return raw


def release():
    path = HERE / "release.json"
    raw = path.read_bytes()
    require(sha(raw) == REVIEW, "Unexpected bridge review")
    data = json.loads(raw)
    require(set(data["artifacts"]) == {"yabridge", "yabridgectl"}, "Missing bridge artifact")
    require(set(data["files"]) == {PREFIX + name for name in REQUIRED}, "Wrong bridge inventory")
    for package, artifact in data["artifacts"].items():
        run = artifact["workflow_run"]
        require(run["head_sha"] == data["commit"] and run["id"] == 42525811143
                and run["repository_id"] == run["head_repository_id"] == 237950347
                and artifact["name"] == f"{package}-{data['version']}.tar.gz",
                "Mixed bridge revisions")
    return data


def payload(directory, package, info):
    artifact = info["artifacts"][package]
    raw = read_checked(directory / (package + ".zip"), artifact["size_in_bytes"],
                       artifact["digest"].removeprefix("sha256:"))
    with zipfile.ZipFile(io.BytesIO(raw)) as archive:
        require(archive.namelist() == [artifact["name"]], "Unexpected ZIP layout")
        tar = archive.read(artifact["name"])
    require(sha(tar) == artifact["tar_sha256"], "Unexpected inner archive")
    selected = REQUIRED - {"yabridgectl"} if package == NAME else {"yabridgectl"}
    ignored = ({"README.md", "CHANGELOG.md", "yabridge-host-32.exe", "yabridge-host-32.exe.so"}
               if package == NAME else {"README.md"})
    expected = {package + "/" + leaf for leaf in selected | ignored} | {package}
    result = {}
    with tarfile.open(fileobj=io.BytesIO(tar), mode="r:gz") as archive:
        for member in archive:
            require(member.name in expected, "Unexpected or duplicate archive member")
            expected.remove(member.name)
            if member.name == package:
                require(member.isdir(), "Expected an archive directory")
                continue
            require(member.isreg(), "Unexpected special archive member")
            leaf = member.name.split("/")[1]
            if leaf in ignored:
                continue
            rel = PREFIX + leaf
            pin = info["files"][rel]
            require(member.mode == pin["mode"] == 0o755 and member.size == pin["size"],
                    f"Wrong mode or size: {leaf}")
            content = archive.extractfile(member).read()
            require(sha(content) == pin["sha256"], f"Wrong payload: {leaf}")
            if leaf in VERSIONED:
                require(info["version"].encode() in content, f"Unexpected bridge version: {leaf}")
            result[rel] = content
    require(not expected, "Incomplete upstream archive")
    return result


def save(path, data):
    b.write(path, json.dumps(data, sort_keys=True, indent=2, ensure_ascii=False) + "\n")


def source_bytes(source, info):
    """Reconstruct upstream's Git tree, including executable bits, without unpacking."""
    src = info["source"]
    require(source.name == src["name"], "Use the reviewed source archive name")
    raw = read_checked(source, src["size"], src["sha256"])
    nodes = {}
    with tarfile.open(fileobj=io.BytesIO(raw), mode="r:gz") as archive:
        require(archive.pax_headers.get("comment") == info["commit"], "Wrong source revision")
        for entry in archive:
            path = b.clean(entry.name).relative_to("yabridge-" + info["commit"])
            if entry.isdir():
                continue
            require(entry.isreg() and path not in nodes, "Unexpected source entry")
            mode = b"100755" if entry.mode & 0o111 else b"100644"
            nodes[path] = (mode, git_object(b"blob", archive.extractfile(entry).read()))
    require(git_tree(nodes) == TREE, "Unexpected source tree")
    return raw


def exported(path):
    symbols = subprocess.check_output(["readelf", "-W", "--dyn-syms", path], text=True,
                                      env=b.ENV, timeout=15)
    return {f[7] for line in symbols.splitlines() if len(f := line.split()) >= 8
            and f[4:6] == ["GLOBAL", "DEFAULT"] and f[6] != "UND"}


def check(root):
    """Check a standalone runtime or this runtime inside a larger Studio tree."""
    info = release()
    require(b.digest(root / b.MANIFEST) == TARGET, "Unexpected candidate runtime")
    report = b.verify(root, partial=True)
    require(b.digest(root / BUILD) == REVIEW, "Unexpected provenance")
    manifest = json.loads((root / b.MANIFEST).read_bytes())
    actual = {k: v for k, v in manifest["files"].items() if k.startswith(PREFIX)}
    require(actual == info["files"], "Wrong bridge inventory")
    source_bytes(root / b.DATA / "sources" / NAME / info["source"]["name"], info)
    vst.bridge_files(root)
    for kind, names in ENTRY_POINTS.items():
        for prefix in ("", "chainloader-"):
            path = root / PREFIX / f"libyabridge-{prefix}{kind}.so"
            require(names | {"yabridge_version"} <= exported(path), f"Missing export: {path.name}")
    require({"main", "__wine_spec_nt_header"} <= exported(root / PREFIX / "yabridge-host.exe.so"),
            "Missing Winelib exports")
    require(set(vst.dlls(root, True, True)) == set(vst.DXVK + vst.VKD3D), "Wrong DLL selection")
    return dict(report, runtime_sha256=TARGET, version=info["version"])


def merge(base, root, archives, source):
    info = release()
    files = payload(archives, NAME, info) | payload(archives, "yabridgectl", info)
    require(set(files) == set(info["files"]), "Missing bridge payload")
    src = info["source"]
    code = source_bytes(source, info)
    data = json.loads(read_checked(base / b.MANIFEST, 353265, BASE))
    old_status = b.verify(base, partial=True)
    require({rel for rel in data["files"] if rel.startswith(PREFIX)} == set(files), "Wrong base bridge")
    # No symlinks, no package hooks, no mixed old/new files, even for the identical launcher.
    for rel in data["files"]:
        if rel in files:
            b.put(io.BytesIO(files[rel]), root / rel, 0o755)
        else:
            b.copy_file(base / rel, root / rel, base)
    require(b.inventory(root) == data["files"] | info["files"], "Changed runtime")
    source_dir = b.DATA / "sources" / NAME
    b.put(io.BytesIO(code), root / source_dir / source.name, 0o644)
    require(b.digest(root / source_dir / source.name) == src["sha256"], "Changed source")
    save(root / BUILD, info)
    require(b.digest(root / BUILD) == REVIEW, "Changed review")
    version = info["version"]
    meta = data["components"][NAME]
    meta.update(b.analyze(NAME, root / PREFIX, version))
    meta.update(version=version, utility="yabridgectl=" + version, origin="github-actions",
                commit=info["commit"], provenance=str(BUILD), provenance_sha256=REVIEW)
    index = root / b.DATA / "sources/SOURCES.json"
    sources = json.loads(index.read_bytes())
    sources[NAME].update(version=version, archive=str(source_dir / source.name))
    save(index, sources)
    report = b.status(root, data["components"])
    old_materials = old_status["missing_materials"].copy()
    old_materials.remove("yabridge:source")
    require(report == dict(old_status, missing_materials=old_materials), "Unexpected host requirements")
    notice = root / b.DATA / "notices/NOTICE.txt"
    text = notice.read_text()
    old = "yabridge / yabridge 5.1.1-10"
    prior = json.dumps(old_status, sort_keys=True)
    require(text.count(old) == text.count(prior) == 1, "Unexpected base notice")
    part = f"yabridge / yabridge + yabridgectl {version} (x64 development snapshot)\nSee notices/yabridge/BUILD.json."
    b.write(notice, text.replace(old, part).replace(prior, json.dumps(report, sort_keys=True)))
    data.update(report, files=b.inventory(root))
    save(root / b.MANIFEST, data)
    b.write(root / b.CHECKSUM, b.digest(root / b.MANIFEST) + "  runtime.json\n")
    return check(root)


def upgrade(base, dest, archives, source):
    require(not dest.resolve().is_relative_to(base.resolve()), "Output inside base runtime")
    require(not dest.exists() and not dest.is_symlink(), "Use a new output directory")
    with tempfile.TemporaryDirectory(prefix=".bridge-", dir=dest.parent) as tmp:
        stage = Path(tmp).resolve() / "stage"
        report = merge(base, stage, archives, source)
        dest.mkdir()
        for item in stage.iterdir():
            item.rename(dest / item.name)
        return report


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", type=Path, help="verify an existing candidate without writing")
    for key in ("base", "out", "archives", "source"):
        parser.add_argument("--" + key, type=Path)
    args = parser.parse_args()
    inputs = (args.base, args.out, args.archives, args.source)
    if args.check and not any(inputs):
        result = check(args.check.resolve(strict=True))
    elif not args.check and all(inputs):
        result = upgrade(args.base.resolve(strict=True), args.out, args.archives, args.source)
    else:
        parser.error("Use --check DIR or --base DIR --out NEW_DIR --archives DIR --source FILE")
    print(json.dumps(result, sort_keys=True))
