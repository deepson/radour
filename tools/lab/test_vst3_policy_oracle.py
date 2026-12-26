#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Exercise the VST3 block comparison independently of Ardour and its scanner."""
from contextlib import redirect_stdout
import io
import unittest

import test_vst3_policy as policy
import test_vst3_policy_linear as ramps


class BlockChecks(unittest.TestCase):
    def setUp(self):
        # Frame 8448 starts the second 256-frame block. Reproduce the
        # independent expected gain change at 8576, with a planar stride.
        self.reference = [.25] * 512 + [-.5] * 512
        self.pcm = ([0.] * 256 + [.09375] * 128 + [.15625] * 128
                    + [0.] * 256 + [-.1875] * 128 + [-.3125] * 128)
        self.trace = (.75, [(0, .375), (127, .375), (128, .625), (255, .625)])

    def check(self, expected, message=""):
        log = io.StringIO()
        with redirect_stdout(log):
            result = policy.compare_block("B", "target", 8448, 256, self.trace, self.pcm,
                                          self.reference, 256, 512)
        self.assertEqual(result, expected, log.getvalue())
        if not expected:
            for detail in ("start=8448 n=256", "initial=", "points=", message):
                self.assertIn(detail, log.getvalue())

    def test_exact_and_implicit_initial_gain(self):
        self.check(True)
        self.trace = (.375, [(128, .625)])
        self.check(True)

    def test_single_right_error(self):
        self.pcm[512 + 256 + 128] = -.1875
        self.check(False, "L/R=[0, 1] R@8576")

    def test_nonfinite_left(self):
        self.pcm[256] = float("nan")
        self.check(False, "L/R=[1, 0] L@8448")

    def test_boundary_in_next_block(self):
        self.trace[1].append((256, .5))
        self.check(False, "invalid_offsets=True")

    def test_reused_last_gain_before_repeat(self):
        self.trace = (.625, [(128, .625)])
        self.check(False, "queue_bad=128")

    def test_collapsed_queue_even_if_pcm_looks_correct(self):
        self.trace = (.25, [(0, .5)])
        self.check(False, "queue_bad=256")


class RampChecks(unittest.TestCase):
    def test_previous_sample_at_minus_one(self):
        actual = list(ramps.models((.125, [(3, .625)]), 5))
        self.assertEqual(actual, [(.25, .125), (.375, .125), (.5, .125), (.625, .625), (.625, .625)])

    def test_same_level_requires_explicit_corner(self):
        missing = (.25, [(128, .875), (255, .37890625)])
        fixed = (.25, [(0, .25)] + missing[1])
        direct = [ramps.expected("first", 8192 + t) for t in range(256)]
        observed = [a for a, _ in ramps.models(missing, 256)]
        self.assertAlmostEqual(observed[0] - direct[0], .625 / 129)
        self.assertEqual(sum(a != b for a, b in zip(observed, direct)), 128)
        self.assertEqual([a for a, _ in ramps.models(fixed, 256)], direct)

    def test_valid_implicit_constant(self):
        self.assertEqual(list(ramps.models((.5, []), 2)), [(.5, .5), (.5, .5)])

    def test_seek_offsets(self):
        offsets = [0, 87, 215, 500, 983, 1023]
        probe = (.25, [(x, ramps.expected("seek", 8233 + x)) for x in offsets])
        ramps.check_points("seek", 8233, 1024, probe)
        self.assertEqual(probe[1][1:-1], [(87, .875), (215, .375), (500, .8125), (983, .125)])
        probe[1].pop(2)
        with self.assertRaises(AssertionError):
            ramps.check_points("seek", 8233, 1024, probe)

    def test_gui_priority(self):
        probe = (.9375, [(0, .9375)])
        ramps.check_points("gui-off", 8192, 1, probe)
        with self.assertRaises(AssertionError):
            ramps.check_points("gui", 8192, 1, probe)
        ramps.check_points("gui", 8192, 1, (.9375, [(0, .25)]))

    def test_last_frame_and_tiny_block(self):
        probe = (.125, [(0, .25), (1, .75)])
        self.assertEqual(list(ramps.models(probe, 2)), [(.25, .25), (.75, .75)])
        with self.assertRaises(AssertionError):
            ramps.check_points("first", 8192, 2, (.25, [(0, .25)]))


if __name__ == "__main__":
    unittest.main()
