#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Independent expected values for the cold-start test. No build or backend."""

import math
import struct
import unittest

from record_guard_cold import shift, timing
from record_guard_edges import samples


class Timing(unittest.TestCase):
    def test_seek(self):
        cue, stop, cold = timing(256, "before")
        self.assertEqual((cue, stop), (3821, 25069))
        self.assertEqual(cold, "prepared 12442 24945 resumed 12459 24962 actual 12459 24962 "
                         "offsets 298 148 change 3821 writing 0 starts 1 origin 12013")
        self.assertEqual(timing(512, "near")[:2], (12012, 25324))

    def test_late(self):
        for mode, first, last in (("after", 12458, 24961), ("shrink", 12426, 24929)):
            with self.subTest(mode=mode):
                cue, stop, cold = timing(256, mode)
                self.assertEqual((cue, stop), (3821, 24813))
                self.assertIn(f"prepared 12442 24945 resumed 12442 24945 actual {first} {last}", cold)
        self.assertIn("actual 12241 24744 offsets 128 100 change 12141 writing 0", timing(64, "edge")[2])
        self.assertIn("actual 12442 24945 offsets 281 148 change 16109 writing 1", timing(256, "running")[2])


class Media(unittest.TestCase):
    def test_full_length_displacement(self):
        ref = struct.pack("<512f", *(math.sin(.00035 * i * i) for i in range(512)))
        self.assertEqual(shift(ref, ref), 0)
        for n in (-17, -16, -9, -1, 1, 9, 16, 17):
            with self.subTest(frames=n):
                moved = ref[4*n:] + ref[:4*n]
                self.assertEqual(shift(moved, ref), n)
                with self.assertRaisesRegex(ValueError, "PCM mismatch at frame 0"):
                    samples(moved, ref, "wrong origin")
        self.assertIsNone(shift(ref[:-4], ref))
        self.assertIsNone(shift(ref[:-1] + bytes([ref[-1] ^ 1]), ref))


if __name__ == "__main__":
    unittest.main()
