#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Compare the actual 7529c2d6 write_object calls against a fragmenting stream.

Use a separate scratch directory. The prepared pair is always read-only.
The optional preparation below stages source only. No Wine or plug-in runs.

    p=tools/lab/wine_probe
    python3 -IB "$p/build_writev.py" --work "$WORK" --out "$WORK/wire-inputs"
    python3 -IB "$p/test_writev_wire.py" --pair "$WORK/wire-inputs" --scratch "$WORK"

Counts are calls to SyncWriteStream::write_some, not a latency or syscall test.
"""
import argparse
import hashlib
import json
from pathlib import Path
import shutil
import subprocess as sp
import sys
import tempfile

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import build_writev as pair

CANDIDATE = "1a4ab1d16f7a77262fd9fc3947487810e6b73b2a9edb4d107683571bad3aeb20"
# Independently calculated with struct.pack using <Q, <i??, optional
# <8d2i12Bi, <i? and optional <i in the order of the C++ test vectors.
GOLDEN = "93482cb2d09938e62595051e3d51c1cffc0b5ba278534abadc3afad4dfc1f16b"


def compare(prepared, scratch):
    # Reuse the pinned native plan without linking the bridge itself.
    manifest = (prepared / "pair.json").read_bytes()
    diff = pair.PATCH.read_bytes()
    pair.require(hashlib.sha256(manifest).hexdigest() == pair.PREPARED, "unknown native plan")
    pair.require(hashlib.sha256(diff).hexdigest() == pair.PATCH_SHA, "unknown writev patch")
    plan = json.loads(manifest)
    pair.require(plan["patch"] == pair.PATCH_SHA, "patch/plan mismatch")
    pair.require(not scratch.is_relative_to(prepared), "choose scratch outside the prepared pair")
    with tempfile.TemporaryDirectory(prefix="writev-wire-", dir=scratch) as name:
        work = Path(name)
        tree = work / "tree"
        shutil.copytree(prepared / "tree", tree, symlinks=True,
                        ignore=shutil.ignore_patterns("unit-??.o"))
        pair.require(not any(p.is_symlink() for p in tree.rglob("*")), "linked sources")
        header = tree / pair.HEADER
        env = pair.inputs.environment(work)

        def patch(reverse=False):
            sp.run(["/usr/bin/patch", "-p1", "--batch", "--fuzz=0",
                    "--reverse" if reverse else "--forward"],
                   input=diff, cwd=tree, env=env, check=True, timeout=10)

        # build_writev.py leaves its header patched after a complete build.
        if pair.sha(header) == CANDIDATE:
            patch(reverse=True)
        pair.require(pair.sha(header) == pair.HEADER_SHA and pair.inputs.tree_hash(tree) == plan["tree"],
                     "not the pinned yabridge tree")
        streams = []
        for label, count in (("control", 48), ("writev", 24)):
            if label == "writev":
                patch()
                pair.require(pair.sha(header) == CANDIDATE, "unexpected patched header")
            test = work / label
            sp.run([plan["compiler"], *plan["flags"], "-I.", HERE / "test_writev_wire.cc",
                    "src/include/llvm/small-vector.cpp", "-o", test],
                   cwd=tree, env=env, check=True, timeout=120)
            result = sp.run([test, label], stdin=sp.DEVNULL, capture_output=True,
                            cwd=work, env=env, timeout=10)
            detail = result.stderr.decode(errors="replace").strip()
            pair.require(result.returncode == 0, f"{label} exited {result.returncode}: {detail}")
            expected = f"frames=24 write_some={count} short_io=1536 cuts=111 ack=1 parameter=2"
            pair.require(detail == expected and len(result.stdout) == 1560, f"{label}: {detail}")
            streams.append(result.stdout)
            print(label, detail, flush=True)
        pair.require(streams[0] == streams[1], "the VST2 byte stream changed")
        digest = hashlib.sha256(streams[0]).hexdigest()
        pair.require(digest == GOLDEN, f"unexpected VST2 reference stream {digest}")
        print("PASS identical VST2 request bytes SHA256", digest)


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter,
                                  allow_abbrev=False)
    cli.add_argument("--pair", type=Path, required=True, help="directory with pair.json and tree/")
    cli.add_argument("--scratch", type=Path, required=True, help="existing temporary workspace")
    args = cli.parse_args()
    compare(args.pair.resolve(strict=True), args.scratch.resolve(strict=True))
