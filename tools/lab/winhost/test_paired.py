# SPDX-License-Identifier: GPL-3.0-or-later
import tempfile
from pathlib import Path
from types import SimpleNamespace
import unittest

from paired import atomic_json, schedule, timed_run, verify
from report import paired_changes, report, summarize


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

    def test_rejected_timings_are_never_valid_pairs(self):
        opt = SimpleNamespace(block=128, gui=False, cycles=112500)
        evidence = dict(sample(), levels=[.5, 1, .25, .96875], input_sha256="input", pcm_sha256="wet")
        native = dict(evidence, backend="native", active_dsp=[], shm_channel_copies=0, pair=0)
        failed = dict(evidence, reason="pcm_mismatch", valid=False, mismatches=2,
                      missing_exchanges_by_slot=[2, 0, 0, 0], shm_channel_copies=1799992,
                      pcm_sha256=None, reference_pcm_sha256="wet")
        with self.assertRaises(ValueError):
            verify(failed, "isolated", opt, "test", native)
        verify(failed, "isolated", opt, "test", native, rejected=True)
        with self.assertRaises(ValueError):
            verify(dict(failed, missing_exchanges_by_slot=[1]*4), "isolated", opt, "test", native,
                   rejected=True)
        group = dict(evidence, backend="grouped", started_unix_ns=302000000000,
                     ended_unix_ns=602000000000,
                     active_dsp=[dict(t, pid=1) for t in evidence["active_dsp"]])
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            atomic_json(root/"128-control-00-native.json", native)
            atomic_json(root/"rejected-128-closed-01-isolated.json", failed)
            atomic_json(root/"128-closed-01-grouped.json", group)
            summary = report(root, pairs=1)
            self.assertFalse(summary["paired"])
            self.assertFalse(summary["grouped_minus_isolated"])
            self.assertFalse(summary["complete"])
            self.assertEqual(summary["attempts"]["128-closed"]["isolated"]["mismatched_blocks"], 2)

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

    def test_compare_paired_runs_before_taking_the_median(self):
        # A median of 140 vs B median of 110 looks faster. Yet B was
        # slower twice (+10 and +20) and faster only once (-70).
        pairs = []
        for a, b in ((100, 110), (140, 160), (160, 90)):
            left, right = sample(), sample()
            left["processing_ns"]["p999"] = a
            right["processing_ns"]["p999"] = b
            pairs.append(dict(isolated=left, grouped=right))
        pairs[-1]["isolated"]["pss_kib"] = 20
        for pair in pairs:
            pair["grouped"]["pss_kib"] = 10
        stats = paired_changes(pairs)
        self.assertEqual(stats["processing_ns"]["p999"], dict(median=10, lower=1, equal=0, higher=2))
        self.assertEqual(stats["xruns"], dict(median=0, lower=0, equal=3, higher=0))
        self.assertIsNone(stats["pss_kib"])
        self.assertIsNone(stats["late_replies"])

    def test_instrumented(self):
        identity = dict(record_flag=False)
        opt = SimpleNamespace(block=128, gui=False, cycles=112500, record_flag=False)
        row = dict(sample(), schema=3, identity=identity, late_replies=1, skipped_calls=0,
                   record_flag=False, max_call_ns_by_slot=[100]*4)
        verify(row, "isolated", opt, identity, None)
        for change in (dict(record_flag=True), dict(skipped_calls=1), dict(late_replies=None),
                       dict(schema=2), dict(max_call_ns_by_slot=[10])):
            with self.assertRaises(ValueError):
                verify(dict(row, **change), "isolated", opt, identity, None)
        self.assertEqual(summarize([row, row])["late_replies"], 2)
        self.assertIsNone(summarize([row, sample()])["skipped_calls"])

    def test_round_up_practical_quanta(self):
        with tempfile.TemporaryDirectory() as folder:
            for block in (256, 512, 1024):
                n = (48000*300+block-1)//block
                self.assertGreaterEqual(n*block, 48000*300)
                root = Path(folder)
                identity = dict(record_flag=True)
                native = dict(sample(), schema=3, identity=identity, backend="native",
                              cycles=n, block_size=block, warmup=(48000+block-1)//block,
                              seconds=n*block/48000, pair=0, shm_channel_copies=0,
                              record_flag=True, late_replies=None, skipped_calls=None,
                              max_call_ns_by_slot=[100]*4, active_dsp=[])
                atomic_json(root/f"{block}-control-00-native.json", native)
                result = report(root, pairs=1, blocks=[block])
                self.assertEqual(len(result["pending"]), 4)


if __name__ == "__main__":
    unittest.main()
