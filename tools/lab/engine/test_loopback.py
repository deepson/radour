# SPDX-License-Identifier: GPL-3.0-or-later
import unittest

import numpy as np

from loopback import estimate, probe


class Loopback(unittest.TestCase):
    def test_gain_noise_dc_inversion(self):
        ref = probe().astype(float)
        for delay in (0, 37, -43, 1024):
            start = 2017
            first = start - delay
            x = -.1*ref[first:first+48000]/512 + .01
            x += np.random.default_rng(100).normal(0, .003, len(x))
            offsets, scores = estimate(ref, x, start)
            self.assertEqual(offsets, [delay]*3)
            self.assertLess(max(scores), -.99)

    def test_no_false_calibration(self):
        ref = probe().astype(float)
        for signal in (np.zeros(30000), np.ones(30000), np.full(30000, np.nan),
                       ref[:1000]/1024, np.random.default_rng(43).normal(0, .01, 30000),
                       np.concatenate((ref[:25000], ref[25089:]))/1024):
            with self.assertRaises(ValueError):
                estimate(ref, signal, 0)


if __name__ == "__main__":
    unittest.main()
