# SPDX-License-Identifier: GPL-3.0-or-later
"""Compare the editor's complete paged fade/automation state in two native hosts."""
import argparse
import hashlib
import json
from pathlib import Path
import shutil
import subprocess as sp
import tempfile
import time

import capture_ui


def read(host, path):
    with sp.Popen([host, path, "--verify"], stdin=sp.PIPE, stdout=sp.PIPE, env={}) as child:
        try:
            seq, token = 0, ""

            def call(op, *args):
                nonlocal seq, token
                request = [1, seq, token, 0, op, *args]
                child.stdin.write(json.dumps(request).encode() + b"\n")
                child.stdin.flush()
                reply = json.loads(child.stdout.readline())
                assert reply["id"] == seq and not reply.get("error"), (op, reply.get("error"))
                token = reply["version"]["instance"]
                seq += 1
                return reply["result"]

            call("hello")
            call("session.open_offline")
            start = time.monotonic()
            regions = call("session.regions")
            rows = []
            at = time.monotonic()
            first = 0
            while True:
                page = call("clip.shapes", first)
                rows.append(page)
                first += len(page["rows"])
                if not page["more"]:
                    break
                assert page["rows"] and first < 16384
            assert first == len(regions)
            print(host, first, "regions", len(rows), "pages",
                  "region ms", round((at - start)*1000), "shapes ms", round((time.monotonic()-at)*1000),
                  flush=True)
            call("session.close")
            assert child.wait(timeout=30) == 0
            return regions, rows
        finally:
            if child.poll() is None:
                child.kill()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--kit", required=True, type=Path, help="synthetic GPUI examples directory")
    parser.add_argument("--original", required=True, type=Path)
    parser.add_argument("--candidate", required=True, type=Path)
    parser.add_argument("--regions", type=int, default=10000)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp).resolve()
        source = args.kit / "Studio"
        path = root / "Studio/Studio.ardour"
        shutil.copytree(source, path.parent)
        capture_ui.prepare(root, "series", 1, args.regions)
        (path.parent / ".dawlab-copy-v1").write_text(path.name)
        digest = hashlib.sha256(path.read_bytes()).digest()
        data = read(args.original.resolve(), path)
        assert hashlib.sha256(path.read_bytes()).digest() == digest
        assert data == read(args.candidate.resolve(), path), "region, fade or automation mismatch"
        assert hashlib.sha256(path.read_bytes()).digest() == digest
        print("PASS identical regions and curve pages, source unchanged")


if __name__ == "__main__":
    main()
