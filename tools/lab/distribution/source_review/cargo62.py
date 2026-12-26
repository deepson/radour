#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Build a local Cargo directory source from the pinned yabridge archive. No downloads."""
import argparse
import hashlib
import io
import json
from pathlib import Path, PurePosixPath
import re
import sys
import tarfile
import tempfile
import tomllib

BRIDGE = "f293ee18dea102d1ee392b06763241f7cd8f70560c4ae239eb6d4ce55148eee0"
YABRIDGE = "yabridge-7529c2d67330f7507649e903ce90782b58153a95"
GIT = "e8d93b465f5d9ad340cd052b64bbc77b8ee107e2"
REFLINK = "ef0b857c2a2ce72c1b2da07a73c9c6c67e8a436f676fa1f12f57b892fbe830d1"
URLS = "bf8368aa5b9e4a2afdd51fd0a65ecdb19fbc9e5b43e5bd19dea4541c9f3c02cf"
CONFIG = f"""[net]
offline = true
[source.crates-io]
replace-with = "local"
[source.reflink]
git = "https://github.com/nicokoch/reflink"
rev = "{GIT}"
replace-with = "local"
[source.local]
directory = "vendor"
"""


def require(ok, message):
    if not ok:
        raise ValueError(message)


def sha(data):
    return hashlib.sha256(data).hexdigest()


def read(path, expected):
    require(path.absolute() == path.resolve() and path.is_file() and path.stat().st_size <= 8 * 1024**2,
            f"Missing or invalid archive: {path.name}")
    raw = path.read_bytes()
    require(sha(raw) == expected, f"Wrong SHA-256: {path.name}")
    return raw


def plan(bridge):
    raw = read(bridge, BRIDGE)
    with tarfile.open(fileobj=io.BytesIO(raw)) as archive:
        lock = tomllib.loads(archive.extractfile(YABRIDGE + "/Cargo.lock").read().decode())
    crates, git = {}, []
    for p in lock["package"]:
        if p.get("source") == "registry+https://github.com/rust-lang/crates.io-index":
            name = p["name"]
            filename = name + "-" + p["version"] + ".crate"
            require(filename not in crates and re.fullmatch(r"[a-z0-9A-Z.+_-]+", filename), "Unexpected crate")
            crates[filename] = (filename, "sha256", p["checksum"], f"https://static.crates.io/crates/{name}/{filename}")
        elif "source" in p:
            require(p["source"] == f"git+https://github.com/nicokoch/reflink?rev={GIT}#{GIT}", "Wrong Git dependency")
            git.append((f"reflink-{GIT}.tar.gz", "pax-commit", GIT, "https://codeload.github.com/nicokoch/reflink/tar.gz/" + GIT))
    rows = sorted(crates.values()) + git
    require(len(crates) == 138 and len(git) == 1, "Incomplete Cargo.lock")
    lines = "".join("\t".join(row) + "\n" for row in rows).encode()
    require(sha(lines) == URLS, "Unexpected Cargo URL plan")
    return rows, lines


def members(raw, root, commit=None):
    seen = set()
    with tarfile.open(fileobj=io.BytesIO(raw), mode="r|gz") as archive:
        if commit:
            require(archive.pax_headers.get("comment") == commit, "Git revision differs")
        for item in archive:
            path = PurePosixPath(item.name).relative_to(root)
            if item.isdir():
                continue
            require(item.isfile() and path.parts and ".." not in path.parts and "\\" not in item.name
                    and path not in seen and item.size <= 32 * 1024**2, "Unexpected source member")
            seen.add(path)
            yield path.as_posix(), archive.extractfile(item).read()


def sources(bridge, cargo):
    rows, _ = plan(bridge)
    for filename, kind, expected, _ in rows:
        git = kind == "pax-commit"
        data = read(cargo / filename, REFLINK if git else expected)
        root = filename.removesuffix(".tar.gz" if git else ".crate")
        files = dict(members(data, root, GIT if git else None))
        info = tomllib.loads(files["Cargo.toml"].decode())["package"]
        identity = info["name"] + "-" + info["version"]
        require(identity == ("reflink-0.1.3" if git else root), "Wrong package identity")
        yield filename, data, identity, files, None if git else expected


def put(root, name, data):
    path = root / name
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("xb") as stream:
        stream.write(data)
    path.chmod(0o600)


def vendor(bridge, cargo, out):
    require(not out.exists() and not out.is_symlink() and not out.resolve().is_relative_to(cargo.resolve()),
            "Use a fresh output directory outside the archive directory")
    with tempfile.TemporaryDirectory(dir=out.parent, prefix=".cargo-offline-") as tmp:
        stage = Path(tmp) / "workspace"
        stage.mkdir(mode=0o700)
        for name, data in members(read(bridge, BRIDGE), YABRIDGE):
            if name in ("Cargo.lock", "Cargo.toml", "COPYING") or name.startswith("tools/yabridgectl/"):
                put(stage, name, data)
        for _, _, identity, files, pin in sources(bridge, cargo):
            folder = stage / "vendor" / identity
            for name, data in files.items():
                put(folder, name, data)
            hashes = {"files": {k: sha(v) for k, v in files.items()}, "package": pin}
            put(folder, ".cargo-checksum.json", json.dumps(hashes, sort_keys=True).encode())
        put(stage, ".cargo/config.toml", CONFIG.encode())
        require(not out.exists() and not out.is_symlink(), "Output appeared during assembly")
        stage.rename(out)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bridge", required=True, type=Path)
    parser.add_argument("--cargo", type=Path)
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    if args.cargo and args.out:
        vendor(args.bridge, args.cargo, args.out)
    elif not args.cargo and not args.out:
        sys.stdout.buffer.write(plan(args.bridge)[1])
    else:
        parser.error("Use --bridge ARCHIVE [--cargo DIR --out NEW_DIR]")


if __name__ == "__main__":
    try:
        main()
    except (OSError, KeyError, ValueError, tarfile.TarError) as error:
        sys.exit(f"Review failed: {error}")
