# SPDX-License-Identifier: GPL-3.0-or-later
import tempfile
from pathlib import Path
from types import SimpleNamespace
import unittest

from paired import atomic_json, schedule, timed_run, verify
from report import report, summarize


def sample():
    stats = dict(p50=20, p99=50, p999=100, max=200)
    return dict(schema=2, pair=1, identity="test", backend="isolated", instances=4,
                cycles=112500, block_size=128, sample_rate=48000, warmup=375, seconds=300,
                started_unix_ns=1000000, ended_unix_ns=301000000000,
                gui=False, latency_samples=0, scheduler_before=dict(policy=0, priority=0),
                scheduler_after=dict(policy=0, priority=0), shm_channel_copies=1800000,
                processing_ns=stats, finish_ns=stats, elapsed_ns=300000000000, deadline_misses=2,
                xruns=0, pss_kib=None, active_dsp=[dict(pid=i, module="dawlab-wine.exe.so",
                                                        policy=0, priority=0) for i in range(4)])


class Tests(unittest.TestCase):
    def test_order_and_duration(self):
        self.assertEqual([mode[0] for _, mode in schedule(5)], list("iggiiggiig"))
        self.assertEqual([48000*300//b for b in (128, 64)], [112500, 225000])

    def test_stop(self):
        with tempfile.TemporaryDirectory() as folder:
            stop = Path(folder)/"stop"
            result = timed_run(["/usr/bin/printf", "ok"], 5, stop)
            self.assertEqual((result.returncode, result.stdout), (0, "ok"))
            stop.touch()
            with self.assertRaises(InterruptedError):
                timed_run(["/usr/bin/sleep", "15"], 5, stop)

    def test_wrong_checkpoint(self):
        opt = SimpleNamespace(block=128, gui=False, cycles=112500)
        verify(sample(), "isolated", opt, "test", None)
        for wrong in [dict(identity="old"), dict(gui=True), dict(cycles=100000),
                      dict(active_dsp=sample()["active_dsp"][:1]*4), dict(shm_channel_copies=0),
                      dict(scheduler_before={}), dict(deadline_misses=None), dict(xruns=None)]:
            with self.assertRaises(ValueError):
                verify(dict(sample(), **wrong), "isolated", opt, "test", None)

    def test_negative_evidence_survives(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder)/"rejected-1.json"
            atomic_json(path, dict(sample(), reason="pcm_mismatch", valid=False))
            summary = report(Path(folder))
            self.assertFalse(summary["clean"])
            self.assertEqual(summary["rejected"][0]["reason"], "pcm_mismatch")
            self.assertFalse(summary["paired"])

    def test_missing_is_not_zero(self):
        with tempfile.TemporaryDirectory() as folder:
            self.assertFalse(report(Path(folder))["complete"])
        result = summarize([sample(), sample()])
        self.assertIsNone(result["median_pss_kib"])
        self.assertEqual((result["xruns"], result["deadline_misses"]), (0, 4))


if __name__ == "__main__":
    unittest.main()
