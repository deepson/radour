#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Check a private Linux Studio source inventory against an external digest."""
import argparse
import hashlib
import json
from pathlib import Path, PurePosixPath
import sys

HERE = Path(__file__).resolve().parent
DATA = "share/dawlab/"
LV2 = "lib/ardour9/LV2/"


def require(ok, message):
    if not ok:
        raise ValueError(message)


def clean(name):
    rel = PurePosixPath(name)
    require(rel.parts and not rel.is_absolute() and ".." not in rel.parts
            and not any(ord(ch) < 32 or ch == "\\" for ch in rel.as_posix()), "Unsafe path")
    return rel


def encoded(data):
    return (json.dumps(data, sort_keys=True, indent=2) + "\n").encode()


def sha(data):
    return hashlib.sha256(data).hexdigest()


def regular(path):
    require(path.is_file() and path.absolute() == path.resolve(), f"Not a regular file: {path.name}")
    return path


def digest(path):
    with regular(path).open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def checked(path, expected):
    require(regular(path).stat().st_size <= 100 * 1024**2, "Oversized source material")
    data = path.read_bytes()
    require(sha(data) == expected, f"Unexpected SHA-256: {path.name}")
    return data


def write(root, name, data):
    path = root / clean(name)
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("xb") as stream:
        stream.write(data)
    path.chmod(0o600)


def inventory(root):
    require(root.absolute() == root.resolve() and root.is_dir() and root.stat().st_mode & 0o777 == 0o700,
            "Expected private directory")
    entries = []
    for path in sorted(root.rglob("*"), key=lambda p: p.as_posix()):
        require(not path.is_symlink(), "Unexpected symbolic link")
        if path.is_dir():
            continue
        require(regular(path).stat().st_mode & 0o777 == 0o600, "Expected private files")
        if path != root / "SHA256SUMS":
            entries.append(f"{digest(path)}  {clean(path.relative_to(root)).as_posix()}\n")
    return "".join(entries).encode()


def verify(root, expected):
    require(checked(root / "SHA256SUMS", expected) == inventory(root), "Inventory mismatch")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    parser.add_argument("sha256", help="Trusted external SHA256SUMS digest")
    args = parser.parse_args()
    try:
        verify(args.root, args.sha256)
    except (ValueError, OSError) as exc:
        sys.exit(f"Review failed: {exc}")
    print("Verified local source inventory. publication_ready=false")
