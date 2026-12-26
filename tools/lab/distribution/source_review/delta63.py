#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Read and compare two local Linux kits. Never import or launch a kit component."""
import argparse
import difflib
import hashlib
import json
from pathlib import Path
import stat
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import verify62 as v

BASE = "4b15a89066521ea54ec89e5280e851bce130a3a33e62b0aec49a520ea35856e2"
OLD = "089acc3d25c7c68e8f041c435b4a73bd66c470bf86873be4c4cb01d877fa5f76"
NEW = "e4f9d5b77045ee6f8b77c928fb7c96d7f45dc6ecd7cb796cf9969ae396e289c1"
SHAPE = "ec97c5361cb1f1d9a89bcce44172204576e22fb83f5efb06c61baa4f1df5a87a"
PARENT = "5c71bbad33cee931c3db114fc11789f50518e0ed"
COMMIT = "14f89959e815bad0158e9155ebb73ac2eb1bc70e"
INSTALLER = "lib/ardour9/dawlab-installer"
COMPAT = "lib/ardour9/dawlab-compat-check"
BEFORE = "07aa911a70e368f2560b50c9ab4fddd6bce76de9725d303da60423a09c835fc1"
AFTER = "070af9497c02908c68fc0e01be3a781f57be176e4ccba17ef708094df79193d7"
CHECKER = "75f12dbd0d94ebe7f4a0fb9b944158aee6363ab4c2b6d3c661bb118c8e69e620"
DELTA = "268ac8ca2f709067f01bc47f1bba7aa8a17eaa4ecbefd8e6eacb0941c6d31b81"


def shape(root):
    v.require(root.is_dir() and root.absolute() == root.resolve(), "Use a canonical package directory")
    entries = {}
    for item in root.rglob("*"):
        mode = item.lstat().st_mode
        v.require(stat.S_ISDIR(mode) or stat.S_ISREG(mode) or stat.S_ISLNK(mode), "Special file in package")
        target = item.readlink() if stat.S_ISLNK(mode) else None
        v.require(target is None or not target.is_absolute(), "Absolute symlink")
        entries[str(item.relative_to(root))] = [mode, str(target) if target else None]
    return entries


def inspect(root, receipt, shape_pin=SHAPE):
    """Check all modes and exact link texts before following any local link."""
    raw = v.checked(root / "SHA256SUMS", receipt)
    entries = shape(root)
    fingerprint = v.sha(json.dumps(entries, sort_keys=True, separators=(",", ":")).encode())
    v.require(fingerprint == shape_pin, "Paths, file types, permissions or symlink targets changed")
    pins = {line[66:]: line[:64] for line in raw.decode().splitlines()}
    payload = {name for name, (mode, _) in entries.items() if not stat.S_ISDIR(mode)} - {"SHA256SUMS"}
    v.require(len(pins) == len(raw.splitlines()) and set(pins) == payload, "Incomplete package inventory")
    for name in sorted(pins):
        resolved = (root / name).resolve(strict=True)
        v.require(resolved.is_relative_to(root.resolve()) and v.digest(resolved) == pins[name],
                  f"File content mismatch: {name}")
    return raw, pins, entries


def git_source(data, expected):
    oid = hashlib.sha1(b"blob " + str(len(data)).encode() + b"\0" + data).hexdigest()
    v.require(oid == expected, "Source does not match the reviewed Git blob")
    return oid


def replace_line(raw):
    suffix = b"  " + INSTALLER.encode() + b"\n"
    old = BEFORE.encode() + suffix
    v.require(raw.count(old) == 1, "Missing or duplicate installer entry")
    return raw.replace(old, AFTER.encode() + suffix)


def verify_addition(out, base):
    v.verify(base, BASE)
    v.verify(out, DELTA)
    original = v.checked(base / "studio62/SHA256SUMS", OLD)
    v.require(v.sha(replace_line(original)) == NEW, "Derived Studio 63 receipt mismatch")


def prepare(base, previous, current, out):
    v.require(not out.exists() and not out.is_symlink() and
              not any(out.resolve().is_relative_to(p.resolve()) for p in (base, previous, current)),
              "Use a new private destination outside the inputs")
    v.verify(base, BASE)
    old, before, previous_shape = inspect(previous, OLD)
    new, after, current_shape = inspect(current, NEW)
    v.require(v.checked(base / "studio62/SHA256SUMS", OLD) == old, "Different Studio 62 baseline")
    v.require(previous_shape == current_shape and previous.stat().st_mode == current.stat().st_mode,
              "Package modes or links differ")
    v.require(new == replace_line(old) and {q for q in before if before[q] != after[q]} == {INSTALLER},
              "Unexpected changes beyond the installer")
    parent = v.checked(previous / INSTALLER, BEFORE)
    source = v.checked(current / INSTALLER, AFTER)
    checker = v.checked(current / COMPAT, CHECKER)
    report = {
        "schema": 1, "publication_ready": False, "private_only": True, "base_inventory": BASE,
        "package_manifests": {"62": OLD, "63": NEW}, "files_checked_per_package": len(before),
        "unchanged_payload": len(before) - 1, "changed_payload": {INSTALLER: [BEFORE, AFTER]},
        "changed_receipt": "SHA256SUMS", "shape": SHAPE,
        "symlinks": sum(bool(target) for _, target in current_shape.values()),
        "directories": sum(stat.S_ISDIR(mode) for mode, _ in current_shape.values()),
        "git_parent": PARENT, "git_revision": COMMIT,
        "git_blobs": {"before": git_source(parent, "0d765e3dadc78cbaa9cd2ed2d74859b68fcf61d6"),
                      "after": git_source(source, "c1f872f35c2cc7e30dad3d823abbaad373149a48"),
                      "compat_check": git_source(checker, "5e81e02d49ae99f21d6b4e1850961544103e0b1a")},
        "open_checks": json.loads((base / "evidence.json").read_bytes())["open_checks"],
    }
    with tempfile.TemporaryDirectory(dir=out.parent, prefix=".delta-") as tmp:
        stage = Path(tmp).resolve() / "kit"
        stage.mkdir(mode=0o700)
        v.write(stage, "evidence.json", v.encoded(report))
        v.write(stage, "tools/lab/distribution/installer.py", source)
        v.write(stage, "tools/lab/distribution/compat_check.py", checker)
        for label, name, first, second in (("installer", INSTALLER, parent, source),
                                           ("receipt", "SHA256SUMS", old, new)):
            patch = difflib.diff_bytes(difflib.unified_diff, first.splitlines(True), second.splitlines(True),
                                       b"a/" + name.encode(), b"b/" + name.encode())
            v.write(stage, label + ".patch", b"".join(patch))
        v.write(stage, "SHA256SUMS", v.inventory(stage))
        v.verify(stage, DELTA)
        v.require(not out.exists() and not out.is_symlink(), "Destination appeared during comparison")
        stage.rename(out)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", required=True, type=Path)
    for name in ("before", "after", "out", "verify"):
        parser.add_argument("--" + name, type=Path)
    args = parser.parse_args()
    inputs = (args.before, args.after, args.out)
    if args.verify and not any(inputs):
        verify_addition(args.verify, args.base)
    elif not args.verify and all(inputs):
        prepare(args.base, *inputs)
    else:
        parser.error("Use --base KIT with --verify DELTA or --before STUDIO62 --after STUDIO63 --out NEW_DIR")
    print(f"Verified Studio 63 delta {DELTA}. publication_ready=false")


if __name__ == "__main__":
    try:
        main()
    except (OSError, KeyError, ValueError, RuntimeError) as error:
        sys.exit(f"Review failed: {error}")
