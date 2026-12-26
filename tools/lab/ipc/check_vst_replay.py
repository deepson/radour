#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Interrupt either VST3 during automation, MIDI and sidechain processing."""

import csv
import io
import sys

sys.dont_write_bytecode = True
from check_vst_checkpoint import run


def validate(report):
    expected = {(q, node, fault, offset) for q in (32, 64, 128, 256, 1024, 0)
                for node in (0, 1) for fault in ("exit", "late")
                for offset in (0, 1, (q or 127) // 2, (q or 127) - 1)}
    sizes = set()
    for row in csv.DictReader(io.StringIO(report)):
        q = int(row.pop("quantum"))
        key = q, int(row.pop("processor")), row.pop("fault"), int(row.pop("offset"))
        expected.remove(key)
        sizes.add(int(row.pop("retained_bytes")))
        want = dict(probes=64, replay_frames=q or 127, resumed_frames=2 * q if q else 18, allocations=0)
        if {k: int(v) for k, v in row.items()} != want:
            raise ValueError(f"{key}: {row} != {want}")
    if expected or len(sizes) != 1 or not 16384 <= sizes.pop() <= 24576:
        raise ValueError(f"Missing scenarios or invalid retained size: {expected}")


if __name__ == "__main__":
    run("replay_probe.cc", validate, __doc__)
