#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Offline, data-only staging of VKD3D-Proton 3.2 and all eight recursive gitlinks."""
import argparse
import gzip
import hashlib
import io
import json
from pathlib import Path, PurePosixPath
import sys
import tarfile
import tempfile

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
import bundle_wine as bundle
import windows_vst as vst

NAME = "vkd3d-proton"
VERSION = "3.2"
ROOT = NAME + "-" + VERSION
SOURCE = ROOT + "-source.tar.gz"
REVIEW = json.loads((HERE / "release.json").read_bytes())
API = "https://api.github.com/repos/HansKristian-Work/vkd3d-proton/releases/tags/v3.2"
require = bundle.require


def urls():
    yield "v3.2.json", API
    asset = REVIEW["asset"]
    yield asset["name"], asset["browser_download_url"]
    for commit, repo in REVIEW["sources"].items():
        yield repo["archive"], f"https://codeload.github.com/{repo['repo']}/tar.gz/{commit}"


def checked(path, digest):
    require(not path.is_symlink() and path.is_file() and path.stat().st_size <= 40 * 1024**2,
            f"Missing or invalid archive: {path.name}")
    raw = path.read_bytes()
    require(hashlib.sha256(raw).hexdigest() == digest, f"SHA256 mismatch: {path.name}")
    return io.BytesIO(raw)


def binaries(inputs, component):
    metadata = inputs / "v3.2.json"
    require(not metadata.is_symlink() and metadata.is_file() and metadata.stat().st_size < 1024**2,
            "Invalid release metadata")
    release = json.loads(metadata.read_bytes())
    asset = REVIEW["asset"]
    require(not release["draft"] and not release["prerelease"] and
            all(release[k] == v for k, v in REVIEW["release"].items()) and
            any(all(a[k] == v for k, v in asset.items()) for a in release["assets"]),
            "Wrong release or asset")
    payload = checked(inputs / asset["name"], asset["digest"].removeprefix("sha256:"))
    require(payload.getbuffer().nbytes == asset["size"], "Wrong release size")
    # Never extract paths from the binary tar. Ignore x86 and the setup program.
    wanted = {f"{ROOT}/x64/{name}": name for name in REVIEW["x64"]}
    with tarfile.open(fileobj=payload, mode="r|*") as archive:
        for entry in archive:
            if entry.name not in wanted:
                continue
            name = wanted[entry.name]
            require(entry.isfile() and entry.size < 10 * 1024**2, "Invalid release member")
            dest = component / "x64" / name
            bundle.put(archive.extractfile(entry), dest, 0o644)
            require(bundle.digest(dest) == REVIEW["x64"][name], f"Wrong {name}")
            bundle.pe(dest, 64, external=True)
            vst.pe64(dest)
    bundle.mandatory(component / "x64", REVIEW["x64"])
    bundle.write(component / "VERSION", VERSION + "\n")


def git_object(kind, data):
    return hashlib.sha1(kind + b" " + str(len(data)).encode() + b"\0" + data).digest()


def git_tree(nodes):
    # Reconstruct the tree including executable bits and direct submodule commits.
    tree = {}
    for path, leaf in nodes.items():
        parent = tree
        for part in path.parts[:-1]:
            parent = parent.setdefault(part.encode() + b"/", {})
        parent[path.name.encode()] = leaf

    def digest(directory):
        data = bytearray()
        for name, item in sorted(directory.items()):
            mode, sha = (b"40000", digest(item)) if isinstance(item, dict) else item
            data.extend(mode + b" " + name.rstrip(b"/") + b"\0" + sha)
        return git_object(b"tree", data)

    return digest(tree).hex()


def links(modules, root):
    children = {PurePosixPath(m["path"]).relative_to(root): (b"160000", bytes.fromhex(sha))
                for sha, m in modules.items() if root in PurePosixPath(m["path"]).parents}
    return {p: v for p, v in children.items() if children.keys().isdisjoint(p.parents)}


def repository(inputs, commit, repo, output, licenses):
    folder = PurePosixPath(repo["path"])
    nodes = links(REVIEW["sources"], folder)
    submodules = len(nodes)
    payload = checked(inputs / repo["archive"], repo["sha256"])
    prefix = repo["repo"].split("/")[-1] + "-" + commit
    with tarfile.open(fileobj=payload, mode="r|gz") as archive:
        require(archive.pax_headers.get("comment") == commit, f"Wrong git revision for {folder}")
        for entry in archive:
            if entry.isdir():
                continue
            path = bundle.clean(entry.name).relative_to(prefix)
            require(entry.isfile() and path not in nodes, f"Bad source entry {path}")
            data = archive.extractfile(entry).read()
            executable = entry.mode & 0o111
            nodes[path] = (b"100755" if executable else b"100644", git_object(b"blob", data))
            if path.name.startswith(("LICENSE", "COPYING", "NOTICE", "AUTHORS")) or "LICENSES" in path.parts:
                bundle.put(io.BytesIO(data), licenses / repo["archive"].removesuffix(".src.tar.gz") / path, 0o644)
            member = tarfile.TarInfo(str(ROOT / folder / path))
            member.mode = 0o755 if executable else 0o644
            member.size = len(data)
            output.addfile(member, io.BytesIO(data))
    require(git_tree(nodes) == repo["tree"], f"Wrong Git tree for {repo['archive']}")
    return len(nodes) - submodules


def prepare(inputs, stage):
    component = stage / NAME
    binaries(inputs, component)
    source = stage / SOURCE
    counts = {}
    with source.open("xb") as file, gzip.GzipFile(filename="", fileobj=file, mode="wb", mtime=0,
                                                compresslevel=5) as gz, tarfile.open(fileobj=gz, mode="w|") as out:
        for commit, repo in REVIEW["sources"].items():
            counts[repo["archive"]] = repository(inputs, commit, repo, out, component / "LICENSES")
    report = dict(REVIEW, files=counts, source={SOURCE: bundle.digest(source)}, urls=dict(urls()))
    bundle.write(component / "LICENSES/provenance.json", json.dumps(report, indent=2) + "\n")
    return report


def publish(dest, action):
    require(not dest.exists() and not dest.is_symlink(), "Use a new output directory")
    with tempfile.TemporaryDirectory(prefix=".vkd3d-", dir=dest.parent) as tmp:
        stage = Path(tmp)
        info = action(stage)
        dest.mkdir()
        for item in stage.iterdir():
            item.rename(dest / item.name)
        return info


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--urls", action="store_true", help="print reviewed inputs only, no download")
    parser.add_argument("--archives", type=Path)
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    if args.urls:
        for filename, url in urls():
            print(filename, url)
    elif args.archives and args.out:
        report = publish(args.out, lambda stage: prepare(args.archives.resolve(strict=True), stage))
        print(sum(report["files"].values()), "source files", report["source"])
    else:
        parser.error("--archives DIR and --out NEW_DIR are required")
