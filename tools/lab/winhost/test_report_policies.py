# SPDX-License-Identifier: GPL-3.0-or-later
"""Offline comparisons only. No JACK, Wine, RTKit or real scheduler calls."""
from pathlib import Path
import tempfile
import unittest

from paired import atomic_json
from report import report
from test_paired import sample

OTHER = (0, 0)
RR5 = (2, 5)
RR20 = (2, 20)


def observed(profile):
    return dict(zip(("policy", "priority"), profile))


def checkpoint(number, mode, *, caller=RR20, dsp=RR5, record=True,
               pss=5000, missed=2, xrun=0, late=1, p999=100, rejected=False):
    row = sample()
    identity = dict(files={"paired": "fixture"}, rtkit=True, normal=False)
    native = mode == "native"
    first = ("isolated" if number % 2 else "grouped")
    start = (number*2 + int(mode != first)) * 301_000_000_000
    workers = [dsp]*4 if isinstance(dsp, tuple) else dsp
    row.update(pair=number, backend=mode, identity=identity, levels=[.5, 1, .25, .96875],
               input_sha256="input", pcm_sha256="reference", valid=not rejected,
               scheduler_before=observed(caller), scheduler_after=observed(caller),
               started_unix_ns=start, ended_unix_ns=start+300_000_000_000,
               deadline_misses=missed, xruns=xrun, pss_kib=None if native else pss,
               processing_ns=dict(p50=20, p99=50, p999=p999, max=p999+20),
               active_dsp=[] if native else [
                   dict(module="dawlab-wine.exe.so", pid=11+i if mode=="isolated" else 11,
                        tid=100+i, **observed(profile)) for i, profile in enumerate(workers)])
    if native:
        row["shm_channel_copies"] = 0
    if record is not None:
        identity["record_flag"] = record
        row.update(schema=3, record_flag=record, late_replies=None if native else late,
                   skipped_calls=None if native else 0, max_call_ns_by_slot=[100]*4)
    if rejected:
        row.update(pcm_sha256=None, reference_pcm_sha256="reference",
                   reason="pcm_mismatch", mismatches=3, warmup_mismatches=1,
                   missing_exchanges_by_slot=[0, 2, 0, 0], skipped_calls=2,
                   shm_channel_copies=row["shm_channel_copies"]-8)
    return row


class Report(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)

    def put(self, number, mode, **kwargs):
        row = checkpoint(number, mode, **kwargs)
        view = "control" if not number else "closed"
        name = f"128-{view}-{number:02d}-{mode}.json"
        path = self.root/(name if row["valid"] else "rejected-"+name)
        atomic_json(path, row)
        return path, row

    def read(self, n=1):
        return report(self.root, pairs=n, blocks=[128])

    def test_requested_rtkit_does_not_replace_observed_threads(self):
        self.put(0, "native")
        self.put(1, "isolated", missed=9, xrun=2)
        self.put(1, "grouped", caller=OTHER, dsp=[RR5, OTHER, OTHER, OTHER])
        result = self.read()
        row, = result["pair_details"]["128-closed"]
        self.assertEqual(result["requested"], {"normal":False, "rtkit":True})
        self.assertIn("128-closed", result["paired"])
        self.assertFalse(result["by_policy"] or result["grouped_minus_isolated"])
        self.assertFalse(row["comparable"])
        self.assertIsNone(row["grouped_minus_isolated"])
        self.assertEqual(set(row["excluded"]), {"caller_policy", "caller_priority",
                                                "grouped_mixed_dsp", "dsp_policy", "dsp_priority"})
        self.assertEqual(row["isolated"]["caller"]["name"], "SCHED_RR")
        self.assertEqual(row["grouped"]["caller"]["name"], "SCHED_OTHER")
        self.assertEqual(row["isolated"]["deadline_misses"], 9)
        self.assertEqual(row["isolated"]["xruns"], 2)
        self.assertEqual(row["isolated"]["transport"], "record_flag")
        self.assertEqual([(t["tid"], t["priority"]) for t in row["grouped"]["active_dsp"]],
                         [(100, 5), (101, 0), (102, 0), (103, 0)])

    def test_priority_and_policy_are_independent(self):
        self.put(0, "native")
        for i, change in enumerate([dict(caller=(2, 10)), dict(dsp=(2, 4)),
                                    dict(dsp=(1, 5)), dict(caller=(1, 20))], 1):
            self.put(i, "isolated")
            self.put(i, "grouped", **change)
        result = self.read(4)
        self.assertEqual([p["excluded"] for p in result["pair_details"]["128-closed"]],
                         [["caller_priority"], ["dsp_priority"], ["dsp_policy"], ["caller_policy"]])
        self.assertFalse(result["by_policy"])

    def test_mixed_workers_cannot_be_mapped_to_inserts_by_tid(self):
        self.put(0, "native")
        self.put(1, "isolated", dsp=[RR5, RR5, OTHER, OTHER])
        self.put(1, "grouped", dsp=[OTHER, RR5, OTHER, RR5])
        self.put(2, "isolated", dsp=[RR5, RR5, RR5, OTHER])
        self.put(2, "grouped", dsp=[OTHER, OTHER, OTHER, RR5])
        rows = self.read(2)["pair_details"]["128-closed"]
        self.assertEqual(rows[0]["excluded"], ["isolated_mixed_dsp", "grouped_mixed_dsp"])
        self.assertIn("dsp_priority", rows[1]["excluded"])
        self.assertTrue(all(not row["comparable"] for row in rows))

    def test_strata_use_both_arms_or_neither_and_keep_ba_sign(self):
        self.put(0, "native")
        for n, (a, b) in enumerate([(100, 110), (140, 160), (160, 90)], 1):
            self.put(n, "isolated", p999=a, pss=None if n==1 else 6000, missed=3)
            self.put(n, "grouped", p999=b, pss=1 if n==1 else 5000, missed=9)
        self.put(4, "isolated", dsp=(2, 6), p999=200)
        self.put(4, "grouped", dsp=(2, 6), p999=400)
        self.put(5, "isolated", p999=50000, pss=999999)
        self.put(6, "grouped", p999=50000, pss=999999)
        self.put(6, "isolated", caller=OTHER)
        result = self.read(6)
        first, second = result["by_policy"]["128-closed"]
        self.assertEqual(first["pair_numbers"], [1, 2, 3])
        self.assertEqual(first["pss_pair_numbers"], [2, 3])
        self.assertEqual(first["pss_kib"]["grouped_median"], 5000)
        self.assertEqual(first["pss_kib"]["grouped_minus_isolated"]["median"], -1000)
        self.assertEqual(first["processing_ns"]["p999"]["grouped_minus_isolated"]["median"], 10)
        self.assertEqual(second["pair_numbers"], [4])
        self.assertEqual(second["dsp"]["priority"], 6)
        self.assertEqual(second["processing_ns"]["p999"]["grouped_minus_isolated"]["median"], 200)
        overall = result["grouped_minus_isolated"]["128-closed"]
        self.assertEqual(overall["pairs"], 4)
        self.assertIsNone(overall["pss_kib"])
        rows = result["pair_details"]["128-closed"]
        self.assertEqual(rows[1]["order"], ["grouped", "isolated"])
        self.assertEqual(rows[1]["grouped_minus_isolated"]["processing_ns"]["p999"], 20)
        self.assertEqual(rows[1]["grouped_minus_isolated"]["deadline_misses"], 6)
        self.assertEqual(rows[4]["excluded"], ["missing_grouped"])
        self.assertIsNone(rows[4]["grouped"])
        self.assertEqual(rows[4]["isolated"]["pss_kib"], 999999)

    def test_legacy_transport_and_counters_are_unknown(self):
        for mode in ("native","isolated","grouped"):
            self.put(int(mode != "native"), mode, record=None)
        result = self.read()
        row, = result["pair_details"]["128-closed"]
        self.assertEqual(row["excluded"], ["unknown_transport"])
        self.assertEqual(row["grouped"]["schema"], 2)
        self.assertIsNone(row["grouped"]["record_flag"])
        self.assertIsNone(row["isolated"]["late_replies"])
        self.assertIsNone(row["isolated"]["skipped_calls"])
        self.assertFalse(result["by_policy"])

    def test_playback_and_no_pss(self):
        for mode in ("native","isolated","grouped"):
            self.put(int(mode != "native"), mode, record=False, pss=None, caller=OTHER, dsp=OTHER)
        result = self.read()
        group, = result["by_policy"]["128-closed"]
        self.assertEqual(group["transport"], "playback")
        self.assertIsNone(group["pss_kib"])
        self.assertFalse(group["pss_pair_numbers"])
        self.assertEqual(group["skipped_calls"]["isolated_median"], 0)
        self.assertFalse(result["coverage_complete"])  # no open editors in the fixture

    def test_pss_is_per_process_and_unknown_is_not_free(self):
        self.put(0, "native")
        a, isolated = self.put(1, "isolated", pss=44)
        b, grouped = self.put(1, "grouped", pss=18)
        atomic_json(a, dict(isolated, pss_by_pid={str(pid): 11 for pid in range(11, 15)}))
        atomic_json(b, dict(grouped, pss_by_pid={"11": 18}))
        group, = self.read()["by_policy"]["128-closed"]
        self.assertEqual(group["pss_kib"]["grouped_minus_isolated"]["median"], -26)
        for values in ({"11": None}, {"11": 72}, {"12": 18}, {"11": 18, "12": 0}):
            with self.subTest(values=values), self.assertRaisesRegex(ValueError, "PSS"):
                atomic_json(b, dict(grouped, pss_by_pid=values))
                self.read()
        atomic_json(b, dict(grouped, pss_kib=None, pss_by_pid={"11": None}))
        self.assertIsNone(self.read()["by_policy"]["128-closed"][0]["pss_kib"])

    def test_unknown_policy_cannot_be_treated_as_other(self):
        self.put(0, "native")
        self.put(1, "isolated", dsp=OTHER)
        self.put(1, "grouped", dsp=(90, 0))
        self.put(2, "isolated", caller=(2, None))
        self.put(2, "grouped")
        rows = self.read(2)["pair_details"]["128-closed"]
        self.assertEqual(rows[0]["excluded"], ["grouped_unknown_scheduler"])
        self.assertIsNone(rows[0]["grouped"]["active_dsp"][0]["name"])
        self.assertEqual(rows[1]["excluded"], ["isolated_unknown_scheduler"])

    def test_canonical_rejection_and_partial_failure_are_visible(self):
        self.put(0, "native")
        self.put(1, "isolated", rejected=True)
        self.put(1, "grouped")
        self.put(2, "grouped", rejected=True)
        result = self.read(2)
        rows = result["pair_details"]["128-closed"]
        self.assertEqual(rows[0]["excluded"], ["rejected_isolated"])
        self.assertEqual(rows[0]["isolated"]["skipped_calls"], 2)
        self.assertEqual(rows[0]["isolated"]["missing_exchanges_by_slot"], [0,2,0,0])
        self.assertEqual(rows[1]["excluded"], ["missing_isolated","rejected_grouped"])
        self.assertEqual(result["attempts"]["128-closed"]["isolated"]["mismatched_blocks"], 2)
        self.assertFalse(result["paired"] or result["by_policy"])
        self.assertEqual(len(result["rejected"]), 2)

    def test_retry_cannot_erase_a_timestamped_rejection(self):
        self.put(0, "native")
        self.put(1, "isolated")
        self.put(1, "grouped")
        prior = checkpoint(1, "grouped", rejected=True)
        del prior["active_dsp"]
        atomic_json(self.root/"rejected-123.json", prior)
        result = self.read()
        self.assertFalse(result["clean"] or result["by_policy"])
        self.assertIsNone(result["rejected"][0]["evidence"]["active_dsp"])
        row, = result["pair_details"]["128-closed"]
        self.assertEqual(row["rejected_files"], ["rejected-123.json"])
        self.assertEqual(row["excluded"], ["rejected_attempt"])

    def test_no_control_cannot_grant_a_comparison(self):
        self.put(1, "isolated")
        self.put(1, "grouped")
        result = self.read()
        row, = result["pair_details"]["128-closed"]
        self.assertIsNone(row["isolated"]["valid"])
        self.assertEqual(row["excluded"], ["missing_control"])
        self.assertFalse(result["attempts"] or result["by_policy"])

    def test_complete_pcm_is_distinct_from_complete_comparison(self):
        self.put(0, "native", caller=OTHER)
        for mode in ("isolated", "grouped"):
            self.put(1, mode)
            path = self.root/f"128-open-01-{mode}.json"
            atomic_json(path, dict(checkpoint(1, mode, caller=OTHER if mode=="grouped" else RR20), gui=True))
        result = self.read()
        self.assertTrue(result["coverage_complete"] and result["clean"] and result["complete"])
        self.assertFalse(result["comparable_complete"])
        self.assertEqual(set(result["paired"]), {"128-open", "128-closed"})
        self.assertEqual(set(result["grouped_minus_isolated"]), {"128-closed"})
        atomic_json(self.root/"128-open-01-grouped.json", dict(checkpoint(1, "grouped"), gui=True))
        self.assertTrue(self.read()["comparable_complete"])

    def test_checkpoint_integrity_is_still_required(self):
        self.put(0, "native")
        self.put(1, "isolated")
        path, valid = self.put(1, "grouped")
        for change in (dict(record_flag=False), dict(pcm_sha256="wrong"), dict(schema=2),
                       dict(schema=4), dict(started_unix_ns=0), dict(identity={"record_flag":False}),
                       dict(skipped_calls=1), dict(active_dsp=valid["active_dsp"][:1]*4)):
            with self.subTest(change=change), self.assertRaises(ValueError):
                atomic_json(path, dict(valid, **change))
                self.read()
        atomic_json(path, valid)
        self.put(1, "grouped", rejected=True)
        with self.assertRaisesRegex(ValueError, "conflicting evidence"):
            self.read()

    def test_incomplete_pairs_do_not_reset_the_order_check(self):
        self.put(0, "native")
        _, first = self.put(1, "isolated")
        path, second = self.put(2, "grouped")
        atomic_json(path, dict(second, started_unix_ns=first["ended_unix_ns"]-1))
        with self.assertRaisesRegex(ValueError, "order"):
            self.read(2)

    def test_consistent_flags_cannot_contradict_the_control_identity(self):
        for mode in ("native", "isolated", "grouped"):
            path, row = self.put(int(mode != "native"), mode, record=True)
            atomic_json(path, dict(row, record_flag=False))
        with self.assertRaisesRegex(ValueError, "record_flag"):
            self.read()


if __name__ == "__main__":
    unittest.main()
