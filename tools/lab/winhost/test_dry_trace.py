# SPDX-License-Identifier: GPL-3.0-or-later
import unittest
from dry_trace import inspect, PERIOD, SCALE


class DryTrace(unittest.TestCase):
    def trace(self, *values):
        return inspect([v/SCALE for v in values])

    def test_exact_wrap(self):
        r = self.trace(PERIOD-1, PERIOD, 1, 2)
        self.assertEqual((r["wrong"], r["events"]), (0, []))

    def test_shift_is_distinct_from_mismatch_count(self):
        r = self.trace(1, 2, 67, 68, 69, 70, 7, 8)
        self.assertEqual((r["wrong"], r["forward"], r["backward"]), (4, 64, 64))
        self.assertEqual(r["events"], [dict(at=2, shift=64), dict(at=6, shift=-64)])

    def test_silence_and_a_second_jump(self):
        r = self.trace(1, 2, 0, 0, 5, 6, 0, 72)
        self.assertEqual((r["wrong"], r["zeros"], r["invalid_runs"]), (4, 3, 2))
        self.assertEqual((r["forward"], r["backward"]), (64, 0))

    def test_invalid_leading_or_only_sample_is_never_ok(self):
        r = self.trace(0, 0, 3, 4, .5, float("nan"), 7, 8)
        self.assertEqual((r["wrong"], r["invalid"], r["invalid_runs"]), (4, 4, 2))
        self.assertEqual(self.trace(0)["wrong"], 1)
        with self.assertRaises(ValueError):
            self.trace()


if __name__ == "__main__":
    unittest.main()
