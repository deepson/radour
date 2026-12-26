#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Build a reproducible tar.xz and SHA-256 sidecar from an assembled Linux studio."""
import argparse
from contextlib import contextmanager
from dataclasses import dataclass
import hashlib
import lzma
import os
from pathlib import Path
import re
import stat
import tarfile
import tempfile


SUMS = "SHA256SUMS"
LINKS = "share/dawlab/SYMLINKS.txt"
DIRECTORY = os.O_DIRECTORY | os.O_NOFOLLOW | os.O_RDONLY


def safe(name, *, target=False):
    name.encode("utf-8")
    if target:
        # assemble.py produces relative targets with leading ".." only.
        # Avoid x/../y: normalization can change its meaning if x is a link.
        seen_child = False
        for part in name.split("/"):
            if part == ".." and seen_child:
                raise ValueError(f"Ambiguous link: {name!r}")
            if part not in ("", ".", ".."):
                seen_child = True
    if (not name or name.startswith("/") or re.search(r"[\\:\x00-\x1f\x7f]", name)
            or (not target and any(p in ("", ".", "..") for p in name.split("/")))):
        raise ValueError(f"Unsafe path: {name!r}")


@dataclass(frozen=True)
class Entry:
    kind: bytes
    mode: int
    size: int
    link: str
    # Used only for change detection. None of these fields goes into the tar.
    identity: tuple


def inventory(root):
    """Walk physical directories only, even when a name changes during the scan."""
    entries = {}
    inodes = {}

    def visit(folder, path):
        info = os.fstat(folder)
        entries[path] = entry(info, tarfile.DIRTYPE)
        for name in sorted(os.listdir(folder)):
            safe(name)
            key = f"{path}/{name}" if path else name
            info = os.stat(name, dir_fd=folder, follow_symlinks=False)
            if stat.S_ISDIR(info.st_mode):
                child = os.open(name, DIRECTORY, dir_fd=folder)
                try:
                    visit(child, key)
                finally:
                    os.close(child)
            elif stat.S_ISLNK(info.st_mode):
                link = os.readlink(name, dir_fd=folder)
                safe(link, target=True)
                entries[key] = entry(info, tarfile.SYMTYPE, link)
            elif stat.S_ISREG(info.st_mode):
                first = inodes.setdefault((info.st_dev, info.st_ino), key)
                entries[key] = (entry(info, tarfile.REGTYPE) if first == key
                                else entry(info, tarfile.LNKTYPE, first))
            else:
                raise ValueError(f"Unsupported file: {key}")

    def entry(info, kind, link=""):
        if info.st_mode & 0o7000:
            raise ValueError("Special permission bits are not supported")
        return Entry(kind, stat.S_IMODE(info.st_mode),
                     info.st_size if kind == tarfile.REGTYPE else 0, link,
                     (info.st_dev, info.st_ino, info.st_mtime_ns, info.st_ctime_ns))

    visit(root, "")
    if SUMS not in entries or entries[SUMS].kind != tarfile.REGTYPE:
        raise ValueError(f"Missing regular {SUMS}")
    return entries


@contextmanager
def opened(root, name):
    folder = os.dup(root)
    try:
        *parents, leaf = name.split("/")
        for part in parents:
            child = os.open(part, DIRECTORY, dir_fd=folder)
            os.close(folder)
            folder = child
        fd = os.open(leaf, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=folder)
        with os.fdopen(fd, "rb") as stream:
            if not stat.S_ISREG(os.fstat(fd).st_mode):
                raise ValueError(f"Expected regular file: {name}")
            yield stream
    finally:
        os.close(folder)


def resolve(entries, path):
    """Resolve against the inventory, never against the host file system."""
    parts = []
    todo = path.split("/")[::-1]
    hops = 0
    while todo:
        part = todo.pop()
        if part in ("", "."):
            continue
        if part == "..":
            if not parts:
                raise ValueError(f"External link: {path}")
            parts.pop()
            continue
        key = "/".join([*parts, part])
        item = entries.get(key)
        if item is None:
            raise ValueError(f"Dangling link: {path}")
        if item.kind == tarfile.SYMTYPE:
            hops += 1
            if hops > 40:
                raise ValueError(f"Link cycle or too many hops: {path}")
            todo.extend(reversed(item.link.split("/")))
        else:
            if todo and item.kind != tarfile.DIRTYPE:
                raise ValueError(f"Non-directory in link: {path}")
            parts.append(part)
    key = "/".join(parts)
    if not key or path.startswith(key + "/"):
        raise ValueError(f"Recursive directory link: {path}")
    return entries[key].link if entries[key].kind == tarfile.LNKTYPE else key


def verify(entries, manifest, hashes):
    # assemble.py lists file aliases with the hash of the final regular file.
    expected = {}
    for line in manifest.decode("utf-8").split("\n")[:-1]:
        match = re.fullmatch(r"([0-9a-f]{64})  (.+)", line)
        if not match:
            raise ValueError(f"Malformed {SUMS} row: {line!r}")
        digest, name = match.groups()
        safe(name)
        if name in expected or name == SUMS:
            raise ValueError(f"Duplicate or recursive checksum: {name}")
        expected[name] = digest
    if not expected or not manifest.endswith(b"\n"):
        raise ValueError(f"Empty or truncated {SUMS}")

    links = []
    for path, item in entries.items():
        if path == SUMS or item.kind == tarfile.DIRTYPE:
            continue
        if item.kind == tarfile.SYMTYPE:
            links.append(f"{path} -> {item.link}\n")
        target = resolve(entries, path) if item.link else path
        if entries[target].kind == tarfile.DIRTYPE:
            if LINKS not in entries:
                raise ValueError(f"Unlisted directory link: {path}")
            continue
        if target == SUMS or expected.pop(path, None) != hashes[target]:
            raise ValueError(f"{SUMS} mismatch or unlisted file: {path}")
    if expected:
        raise ValueError(f"Missing file: {next(iter(expected))}")
    if LINKS in entries and hashlib.sha256("".join(links).encode()).hexdigest() != hashes.get(LINKS):
        raise ValueError(f"Links disagree with {LINKS}")


def header(base, path, item):
    info = tarfile.TarInfo(f"{base}/{path}" if path else base)
    info.type, info.mode, info.size = item.kind, item.mode, item.size
    info.linkname = f"{base}/{item.link}" if item.kind == tarfile.LNKTYPE else item.link
    info.uid = info.gid = info.mtime = 0
    info.uname = info.gname = ""
    return info


def write_archive(file, root, base, entries):
    with tarfile.open(file, "w:xz", format=tarfile.PAX_FORMAT, encoding="utf-8", preset=2) as tar:
        for path, item in entries.items():
            info = header(base, path, item)
            if info.isreg():
                with opened(root, path) as stream:
                    tar.addfile(info, stream)
            else:
                tar.addfile(info)


def verify_archive(file, base, entries, manifest):
    hashes = {}
    with lzma.open(file, "rb") as compressed, tarfile.open(
            fileobj=compressed, mode="r|", encoding="utf-8") as tar:
        for path, item in entries.items():
            actual = tar.next()
            wanted = header(base, path, item)
            # tarfile already validates the header checksum at read time.
            if actual is not None:
                wanted.chksum = actual.chksum
            if actual is None or actual.get_info() != wanted.get_info():
                raise ValueError(f"Wrong archive header: {path}")
            if actual.isreg():
                with tar.extractfile(actual) as stream:
                    if path == SUMS:
                        if stream.read() != manifest:
                            raise ValueError(f"Archived {SUMS} changed")
                    else:
                        hashes[path] = hashlib.file_digest(stream, "sha256").hexdigest()
        if tar.next() is not None:
            raise ValueError("Unexpected archive member")
        # Reach the XZ footer even when tar has already stopped at its end marker.
        while compressed.read(1024 * 1024):
            pass
    verify(entries, manifest, hashes)


def build(studio, out):
    if studio.is_symlink():
        raise ValueError("Studio must be a physical directory")
    studio = studio.resolve(strict=True)
    safe(studio.name)
    safe(out.name)
    out = out.parent.resolve(strict=True) / out.name
    sidecar = out.with_name(out.name + ".sha256")
    if out.is_relative_to(studio):
        raise ValueError("Output must be outside the studio")
    for path in (out, sidecar):
        if os.path.lexists(path):
            raise FileExistsError(f"Already exists: {path}")

    with tempfile.TemporaryDirectory(dir=out.parent, prefix=".archive-") as work:
        archive = Path(work) / "studio.tar.xz"
        checksum = Path(work) / "checksum"
        root = os.open(studio, DIRECTORY)
        try:
            entries = inventory(root)
            with opened(root, SUMS) as stream:
                manifest = stream.read()
            hashes = {}
            for path, item in entries.items():
                if item.kind == tarfile.REGTYPE and path != SUMS:
                    with opened(root, path) as stream:
                        hashes[path] = hashlib.file_digest(stream, "sha256").hexdigest()
            verify(entries, manifest, hashes)
            write_archive(archive, root, studio.name, entries)
            verify_archive(archive, studio.name, entries, manifest)
            if inventory(root) != entries:
                raise ValueError("Studio changed during packaging")
        finally:
            os.close(root)

        with archive.open("rb") as stream:
            digest = hashlib.file_digest(stream, "sha256").hexdigest()
        row = f"{digest}  {out.name}\n"
        checksum.write_text(row, encoding="utf-8")
        # Both links are no-clobber operations, including races after preflight.
        os.link(archive, out)
        try:
            os.link(checksum, sidecar)
        except OSError:
            if out.lstat().st_ino == archive.stat().st_ino:
                out.unlink()
            raise
        return row


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--studio", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True, help="New .tar.xz path")
    args = parser.parse_args()
    try:
        print(build(args.studio, args.out), end="")
    except (ValueError, OSError, EOFError, lzma.LZMAError, tarfile.TarError) as error:
        parser.exit(1, f"archive: {error}\n")


if __name__ == "__main__":
    main()
