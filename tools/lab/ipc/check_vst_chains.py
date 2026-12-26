#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Compare serial VST3 layouts by data movement only. No timing loop."""

import argparse
import csv
import io
import os
from pathlib import Path
import resource
import subprocess
import sys
import tempfile


def validate(report):
    expected = {(layout, depth, channels) for layout in ("private", "relay", "group")
                for depth in (2, 4) for channels in (1, 2, 6)}
    for row in csv.DictReader(io.StringIO(report)):
        layout = row.pop("layout")
        fields = {key: int(value) for key, value in row.items()}
        d, c = fields["nodes"], fields["channels"]
        expected.remove((layout, d, c))
        hosts = 1 if layout == "group" else d
        hops = d - 1 if layout == "private" else 0
        # Golden totals for the fixed 25-block input, independent of layout.
        markers, points, calls = {2: (370, 352, 511), 4: (502, 807, 674)}[d]
        pcm = c * 5300 * 4
        events = markers * 16 + points * 10
        copies = 25 * (c + 1 + 2 * (d + 1))
        want = dict(nodes=d, channels=c, processes=hosts, blocks=25, frames=5300,
                    markers=markers, points=points, dsp_calls=calls, requests=25 * hosts,
                    edge_copies=copies * 2, edge_pcm=pcm * 2, edge_events=events * 2,
                    inter_copies=copies * hops, inter_pcm=pcm * hops, inter_events=events * hops)
        if fields != want:
            raise ValueError(f"{layout}: {fields} != {want}")
    if expected:
        raise ValueError(f"Missing layouts: {expected}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--ubsan", action="store_true", help="enable undefined behavior checks")
    args = parser.parse_args()
    src = Path(__file__).resolve().parent
    flags = [os.environ.get("CXX", "c++"), "-std=c++17", "-Wall", "-Wextra", "-Werror",
             "-O2", "-ffp-contract=off", "-isystem", src.parents[2] / "libs" / "vst3"]
    if args.ubsan:
        flags += ["-fsanitize=undefined", "-fno-sanitize-recover=all"]
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    with tempfile.TemporaryDirectory(prefix="lab-vst-chain-") as work:
        env = dict(PATH=os.environ.get("PATH", os.defpath), HOME=work, TMPDIR=work, LC_ALL="C")

        def command(argv):
            return subprocess.check_output(argv, cwd=work, env=env, text=True, timeout=30)

        for name in ("ring", "vst_ipc"):
            command([*flags, "-c", src / (name + ".cc"), "-o", name + ".o"])
        for name in ("vst_probe", "vst_chain"):
            command([*flags, src / (name + ".cc"), "ring.o", "vst_ipc.o", "-o", name])
        if command(["./vst_probe", "--functional-only"]):
            raise RuntimeError("Unexpected output from the untimed regression test")
        report = command(["./vst_chain"])
        validate(report)
        sys.stdout.write(report)


if __name__ == "__main__":
    main()
