# SPDX-License-Identifier: GPL-3.0-or-later
"""Build a private, tested ACE LV2 bundle. Never install to the user's LV2_PATH."""
import argparse
import hashlib
from pathlib import Path
import tempfile

import check
import strict

INDEX = "729d7282969b46b7f2856d3addae776d9169ffa401d39e5d51a4cd2ef2633226"
FILES = ("adapter.so", "adapter.ttl", "bridge-host", "manifest.ttl")


def package(box):
    if not box.is_absolute() or box.resolve() != box:
        raise ValueError("Expected the absolute candidate-40 directory without symlinks")
    index = (box / "SHA256SUMS").read_bytes()
    if hashlib.sha256(index).hexdigest() != INDEX:
        raise ValueError("Expected the pinned candidate-40 manifest")
    return {path: digest for digest, path in (line.split("  ", 1) for line in index.decode().splitlines())}


def install(root, box, fixtures=None):
    index = package(box)
    # Test the very binaries we install, including the executable sidecar.
    with tempfile.TemporaryDirectory(dir=root) as temp:
        build = Path(temp)
        check.check(build, box / "lib/ardour9/LV2", False, fixtures)
        bundle = build / "isolated.lv2"
        if sorted(p.name for p in bundle.iterdir()) != list(FILES):
            raise RuntimeError("Unexpected bundle contents")
        sums = {}
        for name in FILES:
            file = bundle / name
            if file.is_symlink() or not file.is_file():
                raise RuntimeError("Invalid bundle member")
            sums[name] = hashlib.sha256(file.read_bytes()).hexdigest()
        target = root / "lv2/isolated.lv2"
        target.parent.mkdir()
        bundle.rename(target)
    with (root / "SHA256SUMS").open("x") as out:
        for name, digest in sums.items():
            if hashlib.sha256((target / name).read_bytes()).hexdigest() != digest:
                raise RuntimeError("Installed LV2 differs from tested binary")
            print(f"{digest}  lv2/isolated.lv2/{name}", file=out)
    print("PASS private test install", target, flush=True)
    return index


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--box", type=Path, required=True, help="absolute candidate-40 path")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--session", action="store_true", help="full Dummy acceptance, including refusal tests")
    mode.add_argument("--strict", choices=("ok", *strict.FAULTS),
                      help="export one synthetic ACE snapshot, exit 3 on contract refusal")
    args = parser.parse_args()
    directory = Path(tempfile.mkdtemp(prefix="d6-ace-", dir="/tmp"))
    print("D6 scratch", directory, flush=True)
    with tempfile.TemporaryDirectory(dir=directory, prefix="peers-") as peers:
        faults = strict.FAULTS[1:] if args.session else (args.strict,) if args.strict in strict.FAULTS[1:] else ()
        manifest = install(directory, args.box, {mode: Path(peers) / mode for mode in faults})
        if args.session or args.strict:
            import session
            try:
                session.exercise(directory, args.box, manifest, Path(peers), args.strict)
            except strict.Rejected as exc:
                parser.exit(3, f"ACE export refused: {exc}\n")
