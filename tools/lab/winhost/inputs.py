#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Verify local winhost inputs. Network access only with explicit --fetch."""
import argparse
import hashlib
from pathlib import Path
import tarfile
import tempfile
import urllib.request

MANIFEST = Path(__file__).with_name("SHA256SUMS")
# GitHub's tar prefix includes the requested ref, so use the original tag for
# these two archives and check its resolved commit in the PAX header as well.
PROJECTS = {
    "asio": "chriskohlhoff/asio",
    "bitsery": "fraillt/bitsery",
    "function2": "Naios/function2",
    "ghc_filesystem": "gulrak/filesystem",
    "tomlplusplus": "marzer/tomlplusplus",
    "vst3_base": "steinbergmedia/vst3_base",
    "vst3_pluginterfaces": "steinbergmedia/vst3_pluginterfaces",
    "vst3_public_sdk": "steinbergmedia/vst3_public_sdk",
    "vst3sdk": "robbert-vdh/vst3sdk",
}
TAGS = {
    "tomlplusplus": ("v3.4.0", "30172438cee64926dc41fdd9c11fb3ba5b2ba9de"),
    "vst3sdk": ("v3.7.7_build_19-patched", "3ff02a8fb91f8e14f61c4e26130841b51d601575"),
}


def verify(path, digest, commit):
    with path.open("rb") as stream:
        if hashlib.file_digest(stream, "sha256").hexdigest() != digest:
            raise ValueError(f"expected SHA-256 {digest}")
    with tarfile.open(path, "r:gz") as src:
        if src.pax_headers.get("comment") != commit:
            raise ValueError(f"expected Git revision {commit}")


def download(url, path, digest, commit):
    # No partial archives and no overwrites, even on a concurrent fetch.
    with tempfile.TemporaryDirectory(dir=path.parent) as temp:
        staging = Path(temp)/path.name
        with urllib.request.urlopen(url, timeout=30) as response, staging.open("xb") as out:
            while data := response.read(65536):
                if out.tell() + len(data) > 32*1024*1024:
                    raise ValueError("archive exceeds 32 MiB")
                out.write(data)
        verify(staging, digest, commit)
        path.hardlink_to(staging)


def archives(directory, fetch=False):
    if fetch:
        directory.mkdir(mode=0o700, parents=True, exist_ok=True)
    files, errors = [], []
    for line in MANIFEST.read_text().splitlines():
        digest, name = line.split()
        key, rev = name.removesuffix(".tar.gz").split("-", 1)
        ref, commit = TAGS.get(key, (rev, rev))
        url = f"https://codeload.github.com/{PROJECTS[key]}/tar.gz/{ref}"
        path = directory/name
        try:
            if fetch and not path.exists():
                download(url, path, digest, commit)
            verify(path, digest, commit)
            files.append((path, key))
        except (OSError, ValueError, tarfile.TarError) as exc:
            errors.append(f"{name} ({url}): {exc}")
    if errors:
        raise ValueError("\n".join(errors))
    return files


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--fetch", action="store_true", help="download missing pinned sources from GitHub")
    args = parser.parse_args()
    try:
        for path, key in archives(args.directory, args.fetch):
            print("OK", path.name)
    except ValueError as exc:
        parser.error(str(exc))
