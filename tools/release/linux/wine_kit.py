#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Stage a trusted local Wine runtime for development. No prefixes or plugin code."""
import argparse
import hashlib
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "lab/distribution"))
import windows_vst as wine

KIT = "DAW-Lab-Linux-67"  # Stable key for the per-prefix GPUI catalog.
SCANNERS = ("ardour-vst-scanner", "ardour-vst3-scanner")
LIBS = ("libevoral.so.0", "libtemporal.so.0", "libpbd.so.4")
COMPONENTS = ("runtime/wine/", "runtime/dxvk/", "runtime/vkd3d-proton/")


def verify(kit):
    wine.plain(kit)
    wine.wine_pair(argparse.Namespace(wine=None, root=kit))
    directory = wine.plain(kit / "lib/ardour9")
    for item in SCANNERS + LIBS:
        path = (directory / item).resolve(strict=True)
        if path.parent != directory:
            raise ValueError(f"{item} outside scanner directory")
        wine.elf(path, executable=item in SCANNERS)


def copy_runtime(source, dest):
    # Only import files from the three selected components of a trusted kit.
    # No paths to local profiles, installed VSTs or previous bridge binaries.
    count = 0
    for line in (source / "SHA256SUMS").read_text().splitlines():
        digest, sep, name = line.partition("  ")
        if not name.startswith(COMPONENTS):
            continue
        if not sep or not re.fullmatch(r"[a-f0-9]{64}", digest) or any(
                p in ("", ".", "..") for p in name.split("/")):
            raise ValueError("Invalid runtime manifest entry")
        path = wine.plain(source / name)
        wine.regular(path)
        target = dest / name
        target.parent.mkdir(parents=True, exist_ok=True)
        with path.open("rb") as src, target.open("xb") as out:
            shutil.copyfileobj(src, out)
        with target.open("rb") as stream:
            actual = hashlib.sha256()
            for chunk in iter(lambda: stream.read(1024 * 1024), b""):
                actual.update(chunk)
            if actual.hexdigest() != digest:
                raise ValueError(f"Checksum mismatch: {name}")
        target.chmod(0o755 if path.stat().st_mode & stat.S_IXUSR else 0o644)
        count += 1
    if not count:
        raise ValueError("No Wine runtime in SHA256SUMS")
    return count


def stage(source, studio, parent):
    dest = parent / KIT
    if os.path.lexists(dest):
        raise ValueError(f"Choose an empty destination, already exists: {dest}")
    parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=parent, prefix=".radour-runtime-") as temp:
        build = Path(temp) / KIT
        count = copy_runtime(source, build)
        scan = build / "lib/ardour9"
        scan.mkdir(parents=True)
        origin = studio / "lib/ardour9"
        for item in SCANNERS + LIBS:
            path = (origin / item).resolve(strict=True)
            if path.parent != origin:
                raise ValueError(f"Scanner dependency outside Studio: {item}")
            wine.elf(path, executable=item in SCANNERS)
            shutil.copyfile(path, scan / item)
            (scan / item).chmod(0o755 if item in SCANNERS else 0o644)
        verify(build)
        subprocess.run(["mv", "-Tn", "--", build, dest], check=True)
        if build.exists():
            raise ValueError(f"Refusing to overwrite {dest}")
    print(f"Staged {count} runtime files and two matching scanners")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--parent", type=Path, default=Path("local"),
                        help="Directory containing GPUI, default local")
    parser.add_argument("--studio", type=Path, default=Path("local/Studio"))
    parser.add_argument("--from-kit", type=Path, help="Trusted local Studio kit with SHA256SUMS")
    args = parser.parse_args()
    parent = args.parent.resolve()
    try:
        if args.from_kit:
            stage(args.from_kit.resolve(strict=True), args.studio.resolve(strict=True), parent)
        verify(parent / KIT)
        print("PASS Wine and VST scanner layout", parent / KIT)
    except (OSError, ValueError, wine.Problem) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
