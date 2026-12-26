#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Offline checks for the timing and PCM assertions. No build or audio backend."""

import math
import struct
import unittest

from record_guard_edges import boundary, samples


class Timing(unittest.TestCase):
    def test_preceding_cycles(self):
        for block, out, missing, stop, cycles in (
                (64, 24557, 96, 24685, 2),
                (128, 24557, 144, 24813, 2),
                (256, 24557, 240, 24813, 1),
                (512, 24813, 176, 25325, 1),
                (1024, 25325, 48, 26349, 1)):
            with self.subTest(block=block):
                self.assertEqual(boundary(block, "safe"), (stop, 12503, cycles))
                self.assertEqual(boundary(block, "short-stop"), (out, 12503 - missing, cycles))
                previous, frames, _ = boundary(block, "one-before")
                self.assertEqual(previous, stop - block)
                self.assertEqual(12503 - frames, missing - (cycles - 1) * block)
                self.assertLess(frames, 12503)

    def test_one_frame(self):
        self.assertEqual(boundary(256, "aligned"), (24797, 12503, 1))
        self.assertEqual(boundary(256, "last-frame"), (24796, 12502, 2))
        self.assertEqual(boundary(256, "plus-one"), (25052, 12503, 2))


class PCM(unittest.TestCase):
    def test_shift_and_tail(self):
        ref = struct.pack("<512f", *(math.sin(.00035 * i * i) for i in range(512)))
        samples(ref, ref, "valid")
        for shift in (1, 48):
            moved = ref[4 * shift:] + ref[:4 * shift]
            with self.subTest(shift=shift), self.assertRaisesRegex(ValueError, "frame 0$"):
                samples(moved, ref, "shifted")
        with self.assertRaisesRegex(ValueError, "frame 511$"):
            samples(ref[:-1] + bytes([ref[-1] ^ 1]), ref, "last")
        with self.assertRaisesRegex(ValueError, "reference size"):
            samples(ref[:-4], ref, "short")

    def test_weak_reference(self):
        period = struct.pack("<48f", *(math.cos(math.tau * i / 48) for i in range(48)))
        with self.assertRaisesRegex(ValueError, "ambiguous"):
            samples(period * 10, period * 10, "tone")
        with self.assertRaisesRegex(ValueError, "missing sweep"):
            samples(bytes(2048), bytes(2048), "silent")


if __name__ == "__main__":
    unittest.main()
