#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Observer controls without a build, audio backend or session."""
from pathlib import Path
import tempfile
import unittest

from record_guard_locate_stress import outcome, verified_fault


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

    def test_plain_play_cannot_rearm(self):
        for mode, target in (("play", 7317), ("autoplay", 9091)):
            self.lines[:3] = [f"PROBE {mode} 0 0 {target} 0",
                              f"DEST 12013 {2*int(mode == 'play')} {2*int(mode == 'autoplay')} 0 0",
                              f"STOP 12013 24557 25069 {target} 1 1 0 1"]
            self.assertIsNone(self.evaluate(mode))
            self.lines[0] = f"PROBE {mode} 0 0 {target} 1"
            with self.assertRaisesRegex(ValueError, "restart"):
                self.evaluate(mode)

    def test_only_the_expected_write_failure_can_pass(self):
        lines = ["[ERROR]: AudioDiskstream 41: cannot write to disk",
                 '[ERROR]: AudioDiskstream "recorder:Voice": cannot flush captured data to disk!',
                 "PROBE fail 5 0 -1 0", "DEST 12013 0 0 0 0", "STOP 12013 24557 25069 25069 0 1 0 1",
                 *self.lines[3:], "PASS 0"]
        done = RuntimeError("stage=0 exit=0 log=test")
        with tempfile.TemporaryDirectory() as tmp:
            case = Path(tmp)
            (case / "profile-0").mkdir()
            log = case / "profile-0/log.txt"
            log.write_text("\n".join(lines))
            self.assertEqual(verified_fault(case, "fail", done), lines)
            self.assertIsNone(verified_fault(case, "fail", RuntimeError("stage=0 exit=1 log=test")))
            log.write_text("\n".join(lines + ["[ERROR]: broken history"]))
            with self.assertRaisesRegex(ValueError, "unexpected fault"):
                verified_fault(case, "fail", done)
            log.write_text("\n".join(lines).replace("25069 0 1 0 1", "25069 1 1 0 1"))
            with self.assertRaisesRegex(ValueError, "false completion"):
                verified_fault(case, "fail", done)

    def test_serial_arm_required(self):
        self.lines[:2] = ["PROBE serial 0 0 7317 1", "DEST 12013 2 0 0 0"]
        self.assertIsNone(self.evaluate("serial"))
        self.lines[0] = "PROBE serial 0 0 7317 0"
        with self.assertRaisesRegex(ValueError, "restart"):
            self.evaluate("serial")


if __name__ == "__main__":
    unittest.main()
