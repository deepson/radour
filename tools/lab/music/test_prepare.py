#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Build a real Dummy graph, checking the raw Lua save *before* populate()."""
import argparse
from pathlib import Path
import tempfile
import xml.etree.ElementTree as ET

from kit import PADS
from make import seed


def check(folder, host):
    seed(folder, host)
    tree = ET.parse(folder / "Music.ardour")

    def outputs(name):
        ports = tree.findall(f'Routes/Route[@name="{name}"]/IO[@direction="Output"]/Port[@type="audio"]')
        return [[c.get("other") for c in p.findall("Connection")] for p in ports]

    master = [["Master/audio_in 1"], ["Master/audio_in 2"]]
    for name in ("Keys", *PADS):
        assert outputs(name) == master, (name, outputs(name))
    expected = [[f"{name}/audio_in {ch}"] for name in PADS for ch in (1, 2)]
    assert outputs("Octet") == expected, outputs("Octet")
    assert len(tree.findall('Routes/Route[@name="Octet"]/IO/Port[@type="midi"]')) == 2


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("host", type=Path)
    parser.add_argument("--repeat", type=int, default=1)
    args = parser.parse_args()
    if args.repeat < 1:
        parser.error("Expected a positive repetition count")
    for n in range(args.repeat):
        with tempfile.TemporaryDirectory() as root:
            check(Path(root) / "Music", args.host.resolve())
        print(f"PASS {n+1}/{args.repeat} live Lua construction and 16 distinct connections", flush=True)
