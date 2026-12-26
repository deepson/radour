#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Observer controls without a build, audio backend or session."""
import unittest

from record_guard_locate_stress import outcome


class TestLocateStress(unittest.TestCase):
    def setUp(self):
        self.lines = [
            "PROBE slow 5 4 -1 0", "DEST 12013 1 0 0 0", "STOP 12013 24557 25069 7317 1 1 0 1",
            "DEST 42019 0 0 0 0", "STOP 42019 50211 50211 50211 1 1 1 2",
        ]
        self.lengths = {(12013, "Voice"): 12503, (12013, "Partner"): 12503,
                        (42019, "Voice"): 7911, (42019, "Partner"): 7894}

    def evaluate(self, mode="slow"):
        return outcome(mode, self.lines, self.lengths, (281, 298), (281, 298))

    def test_require_delay_and_order(self):
        self.assertIsNone(self.evaluate())
        self.lines[0] = "PROBE slow 5 3 -1 0"
        with self.assertRaisesRegex(ValueError, "flush gate"):
            self.evaluate()
        self.lines[0] = "PROBE slow 5 4 -1 0"
        self.lines[1] = "DEST 12013 1 0 1 0"
        with self.assertRaisesRegex(ValueError, "destination"):
            self.evaluate()

    def test_no_late_abort_replay(self):
        self.lines[:3] = ["PROBE slow-abort 5 6 -1 0", "DEST 12013 0 0 0 0", "STOP 12013 24557 25069 25069 1 1 0 1"]
        self.assertIsNone(self.evaluate("slow-abort"))
        self.lines[3] = "DEST 42019 1 0 0 0"
        with self.assertRaisesRegex(ValueError, "stale"):
            self.evaluate("slow-abort")

    def test_exact_loss(self):
        self.lines[:3] = ["PROBE rearm 0 0 24557 0", "DEST 12013 0 0 0 0", "STOP 12013 24557 24557 24557 1 1 0 1"]
        self.lengths[12013, "Voice"] = 12263
        self.lengths[12013, "Partner"] = 12246
        self.assertIn("240/257", self.evaluate("rearm"))
        self.lengths[12013, "Partner"] += 1
        with self.assertRaisesRegex(ValueError, "WAV boundary"):
            self.evaluate("rearm")

    def test_serial_arm_required(self):
        self.lines[:2] = ["PROBE serial 0 0 7317 1", "DEST 12013 2 0 0 0"]
        self.assertIsNone(self.evaluate("serial"))
        self.lines[0] = "PROBE serial 0 0 7317 0"
        with self.assertRaisesRegex(ValueError, "restart"):
            self.evaluate("serial")


if __name__ == "__main__":
    unittest.main()
