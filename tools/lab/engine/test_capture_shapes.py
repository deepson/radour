# SPDX-License-Identifier: GPL-3.0-or-later
"""Compare the editor's complete paged fade/automation state in two native hosts."""
import argparse
import hashlib
import json
from pathlib import Path
import shutil
import statistics
import subprocess as sp
import tempfile
import time

import capture_ui


FIELDS = ("track start id name tags rgroup effects limit sources locked position_locked sync "
          "layer opaque inverse_in inverse_out fade_in fade_out env in_on out_on enabled").split()


def read(host, path, compact=False, repeats=0):
    with sp.Popen([host, path, "--verify"], stdin=sp.PIPE, stdout=sp.PIPE, env={}) as child:
        try:
            seq, token, wire = 0, "", 0

            def call(op, *args):
                nonlocal seq, token, wire
                request = [1, seq, token, 0, op, *args]
                child.stdin.write(json.dumps(request).encode() + b"\n")
                child.stdin.flush()
                data = child.stdout.readline()
                wire += len(data)
                reply = json.loads(data)
                assert reply["id"] == seq and not reply.get("error"), (op, reply.get("error"))
                token = reply["version"]["instance"]
                seq += 1
                return reply["result"]

            hello = call("hello")
            if compact:
                assert hello["shape_rows"] == 1
            call("session.open_offline")
            start = time.monotonic()
            regions = call("session.regions")
            at = time.monotonic()

            def pages(packed):
                rows, first = [], 0
                while True:
                    page = call("clip.shapes", {"rows": first} if packed else first)
                    rows.append(page)
                    first += len(page["rows"])
                    if not page["more"]:
                        break
                    assert page["rows"] and first < 16384
                assert first == len(regions)
                return rows

            before = wire
            rows = pages(compact)
            print(host, "compact" if compact else "named", len(regions), "regions", len(rows), "pages",
                  "region ms", round((at - start)*1000), "shapes ms", round((time.monotonic()-at)*1000),
                  "bytes", wire - before, flush=True)
            if repeats:
                times = {True: [], False: []}
                for i in range(repeats + 1):
                    for mode in (False, True) if i % 2 == 0 else (True, False):
                        began = time.monotonic_ns()
                        pages(mode)
                        elapsed = (time.monotonic_ns() - began) / 1e6
                        if i:
                            times[mode].append(elapsed)
                for mode, ms in times.items():
                    print("compact" if mode else "named", len(ms), "median / max ms",
                          round(statistics.median(ms), 2), round(max(ms), 2), flush=True)
            call("session.close")
            assert child.wait(timeout=30) == 0
            # A smaller wire format may move page boundaries. Compare the
            # actual curve values for every reference in every row.
            clips, lanes, rendered, flags = [], [], {}, set()
            for page in rows:
                curves = page["curves"]
                flags.add((page["fades"], page["show_fades"]))
                rendered.update(page.get("rendered", {}))
                for lane in page["lanes"]:
                    lane["curve"] = curves[lane["curve"]]
                    lanes.append(lane)
                for row in page["rows"]:
                    if compact:
                        assert isinstance(row, list)
                        row = dict(zip(FIELDS, row, strict=True))
                    assert set(row) <= set(FIELDS)
                    for key in ("inverse_in", "inverse_out", "fade_in", "fade_out", "env"):
                        value = row.get(key)
                        row[key] = curves[value] if value is not None else None
                    clips.append(row)
            return regions, clips, lanes, rendered, flags
        finally:
            if child.poll() is None:
                child.kill()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--kit", required=True, type=Path, help="synthetic GPUI examples directory")
    parser.add_argument("--original", required=True, type=Path)
    parser.add_argument("--candidate", required=True, type=Path)
    parser.add_argument("--regions", type=int, default=10000)
    parser.add_argument("--repeats", type=int, default=0,
                        help="additional paired timings on the same host, after one warm-up pair")
    args = parser.parse_args()
    if not 0 <= args.repeats <= 100:
        parser.error("use 0..100 timing pairs")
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
        assert data == read(args.candidate.resolve(), path, compact=True, repeats=args.repeats), "compact shape mismatch"
        assert hashlib.sha256(path.read_bytes()).digest() == digest
        print("PASS identical regions, lanes, fades and curves in named and compact replies, source unchanged")


if __name__ == "__main__":
    main()
