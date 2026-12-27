# SPDX-License-Identifier: GPL-3.0-or-later
"""HOST-RT report invariants. No Wine, JACK, or scheduling privileges."""
import copy
import unittest

import process_pair as bench


def probe(kind="vst2", block=128, n=1024):
    return dict(format=kind, frames=block, blocks=n, checked_samples=(n+512)*2*block, warmup=512,
                priority=0, policy=0, skipped=0, late_including_warmup=0)


class ProcessPair(unittest.TestCase):
    def test_schedule(self):
        plan = list(bench.schedule(64, 5, 8000))
        for kind in bench.FORMATS:
            rows = [(arm,mode,n) for arm,mode,k,block,n in plan if k==kind and block==64]
            self.assertEqual(rows[:2], [("A","counts",1024),("B","counts",1024)])
            self.assertEqual(rows[2:], [(c,"timing",8000) for c in "ABBAABBAAB"])

    def test_smoke_requires_every_sample_and_frame(self):
        plan = list(bench.schedule(128, 0, 1000))
        def trace(kind):
            return dict(probe(kind), calls=dict(sendmsg=1024, recvmsg=2047, ppoll=1023,
                                               eagain=1023, tx=196608, rx=196608))
        rows = [trace("vst2"),trace("vst3")]
        bench.validate(plan, rows)
        self.assertEqual(rows[0]["calls"]["socket_calls"],4094)
        for key in ("blocks","checked_samples","frames","warmup","skipped","sendmsg","recvmsg","tx","rx"):
            bad = copy.deepcopy(rows)
            item = bad[1] if key in bad[1] else bad[1]["calls"]
            item[key] += 1 if key=="skipped" else -1
            with self.subTest(key=key), self.assertRaises(ValueError):
                bench.validate(plan, bad)
        for bad in (rows[:1], rows[::-1], rows*2):
            with self.assertRaises(ValueError):
                bench.validate(plan, bad)

    def test_signed_delta_even_when_candidate_runs_first(self):
        def sample(arm, ns):
            return dict(probe(), arm=arm, ns=[ns]*4, cpu_ns=ns*1024, over_period=1)
        rows = [sample("A",10), sample("B",5), sample("B",11), sample("A",10)]
        rows[1]["over_period"] = 0
        delta = bench.differences(rows, "vst2")
        self.assertEqual(delta["median"]["p999"], -2)
        self.assertEqual(delta["median"]["cpu_ns_per_block"], -2)
        self.assertEqual(delta["pairs"][0]["over_period"], -1)
        with self.assertRaises(ValueError):
            bench.differences(rows[:-1], "vst2")
        for key in ("policy","priority","blocks","frames","warmup"):
            bad = copy.deepcopy(rows)
            bad[2][key] += 1
            with self.subTest(key=key), self.assertRaises(ValueError):
                bench.differences(bad, "vst2")


if __name__ == "__main__":
    unittest.main()
