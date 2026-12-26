# SPDX-License-Identifier: GPL-3.0-or-later
"""Synthetic comparisons only. No plugin, Wine, audio backend or machine probe."""
import contextlib
import io
import json
import unittest
from unittest.mock import patch

import rt_compare as rt


class Compare(unittest.TestCase):
    def setUp(self):
        self.data = rt.example()
        # Exercise the measured-data decision branch with fixtures only.
        self.data["source"] = "measured"
        self.a, self.b = self.data["runs"][:2]

    def report(self):
        return rt.compare(self.data)

    def blocked(self, *issues):
        report = self.report()
        self.assertEqual(report["recommendation"], "do_not_promote_B")
        self.assertTrue(set(issues) <= set(report["issues"]), report["issues"])
        return report["groups"][0]["results"][0]

    def test_synthetic_never_promoted(self):
        report = rt.compare(rt.example())
        self.assertEqual(report["issues"], [])
        self.assertEqual(report["recommendation"], "simulation_only")

    def test_unordered_pairs(self):
        self.data["runs"].reverse()
        result = self.report()
        self.assertEqual(result["factor"], "host_mode")
        self.assertEqual(result["recommendation"], "consider_B_for_validation")
        self.assertEqual(result["pairs"], 10)
        group = result["groups"][0]
        self.assertEqual(group["totals"]["B"]["cycles"], 562500)
        self.assertEqual(group["seconds_per_side"], 1500)
        self.assertEqual(group["worst"]["A"]["pss_peak_kib"], 400000)
        self.assertEqual(group["median_paired_delta"]["p999_ns"], -50000)
        self.assertEqual(group["median_paired_delta"]["pss_peak_kib"], -100000)
        self.assertEqual(group["median_paired_delta"]["processes_peak"], -3)
        row = group["results"][0]
        self.assertTrue(row["pcm_identical"] and row["state_identical"] and row["gui_passed"])
        self.assertEqual(row["A"]["outliers"], 3)
        self.assertEqual(row["A"]["max_ns"], 600000)

    def test_runtime_factor(self):
        self.data["profiles"]["B"] = {"runtime": "proton-demo", "host_mode": "isolated"}
        self.assertEqual(self.report()["factor"], "runtime")
        self.b["finish_ns"] = self.a["finish_ns"]
        self.blocked("no_consistent_gain")

    def test_shared_savings_without_tail_gain(self):
        for a, b in zip(self.data["runs"][::2], self.data["runs"][1::2]):
            b["finish_ns"] = a["finish_ns"]
        result = self.report()
        self.assertFalse(result["consistent_tail_gain"])
        self.assertTrue(result["consistent_resource_gain"])
        self.assertEqual(result["recommendation"], "consider_B_for_validation")
        self.b["processes_peak"] = self.a["processes_peak"]
        self.blocked("no_consistent_gain")

    def test_one_resource_regression_blocks_median_win(self):
        self.b.update(pss_peak_kib=400001, processes_peak=7)
        self.blocked("worse_pss_peak_kib", "worse_processes_peak")

    def test_deadline_integer_boundary_and_maximum(self):
        for run in self.data["runs"]:
            run["conditions"]["block_size"] = 144  # 3 ms exactly.
        self.b["finish_ns"][-1:] = [[3000000, 2], [3000001, 1]]
        row = self.blocked("B_deadline_misses", "worse_max_ns")
        self.assertEqual(row["B"]["deadline_misses"], 1)
        self.assertEqual(row["B"]["max_ns"], 3000001)
        self.assertEqual(row["B"]["p999_ns"], 450000)

    def test_fractional_deadline(self):
        self.b["finish_ns"][-1:] = [[2666666, 1], [2666667, 2]]
        row = self.blocked("B_deadline_misses")
        self.assertEqual(row["B"]["deadline_misses"], 2)

    def test_baseline_misses_and_candidate_xruns(self):
        self.a["finish_ns"][-1][0] = 3000000
        self.b["xruns"] = 1
        self.blocked("A_deadline_misses", "B_xruns")

    def test_nearest_rank_and_flat_reference(self):
        self.a["finish_ns"] = [[400000, 112500]]
        self.b["finish_ns"] = [[400000, 112388], [420000, 111], [430000, 1]]
        row = self.blocked("worse_outliers")
        self.assertEqual(row["outlier_fence_ns"], 426666)
        self.assertEqual(row["B"]["outliers"], 1)
        self.assertEqual(row["B"]["p999_ns"], 400000)

    def test_little_headroom(self):
        self.b["finish_ns"] = [[2500000, 112500]]
        self.blocked("low_headroom")

    def test_gui_is_a_separate_veto_even_when_closed(self):
        for key in rt.GUI:
            with self.subTest(key=key):
                checks = self.data["runs"][-1]["gui_checks"]
                checks[key] = False
                self.blocked("B_gui_" + key)
                checks[key] = True

    def test_correctness_and_gui(self):
        self.b["pcm_sha256"] = "d" * 64
        self.a["restored_sha256"] = "e" * 64
        self.b["state_sha256"] = "f" * 64
        self.b["gui_checks"]["paint"] = False
        self.a["gui_checks"]["edit"] = False
        row = self.blocked("pcm_mismatch", "state_mismatch", "A_restore_failed",
                           "B_restore_failed", "B_gui_paint", "A_gui_edit")
        self.assertFalse(row["pcm_identical"] or row["state_identical"] or row["gui_passed"])

    def test_reference_drift(self):
        self.a["pcm_sha256"] = self.b["pcm_sha256"] = "d" * 64
        self.blocked("unstable_reference")

    def test_unbalanced_or_missing_gui(self):
        self.data["runs"] = self.data["runs"][:10]
        for run in self.data["runs"]:
            run["order"] = 1 if run["side"] == "A" else 2
        self.blocked("missing_gui_condition", "order_imbalance")

    def test_no_pooling_different_scenarios(self):
        self.a["conditions"]["instances"] = self.b["conditions"]["instances"] = 2
        self.blocked("few_pairs", "missing_gui_condition")

    def test_exposure_and_lost_cycles(self):
        for run in (self.a, self.b):
            run.update(cycles=9999, finish_ns=[[400000, 9999]], resource_samples=1)
        self.b.update(dropped=1, finish_ns=[[400000, 9998]])
        self.blocked("short_run", "sparse_resources", "B_dropped", "unequal_exposure")

    def test_no_duplicate_or_unpaired_runs(self):
        self.data["runs"].append(self.a)
        with self.assertRaises(ValueError):
            self.report()
        self.data["runs"] = [self.a]
        with self.assertRaises(ValueError):
            self.report()

    def test_unmatched_dimensions(self):
        for key in rt.CONDITIONS:
            with self.subTest(key=key):
                conditions = self.b["conditions"]
                old = conditions[key]
                conditions[key] = {"gui": "closed", "manifest_sha256": "0"*64}.get(key, 1)
                with self.assertRaises(ValueError):
                    self.report()
                conditions[key] = old

    def test_malformed_data(self):
        for key, value in (("order", 1), ("cycles", 112501), ("pss_peak_kib", -1),
                           ("resource_samples", 100), ("gui_checks", {}), ("pcm_sha256", "bad"),
                           ("finish_ns", [[200, 1], [100, 112499]]), ("xruns", True),
                           ("finish_ns", [[100, 112499], [100, 1]]), ("processes_peak", float("nan"))):
            with self.subTest(key=key):
                old = self.b[key]
                self.b[key] = value
                with self.assertRaises(ValueError):
                    self.report()
                self.b[key] = old

    def test_zero_or_two_changes(self):
        for profile in (self.data["profiles"]["A"], {"runtime": "proton", "host_mode": "shared"}):
            self.data["profiles"]["B"] = profile
            with self.assertRaises(ValueError):
                self.report()

    def test_cli_json_and_duplicate_keys(self):
        out = io.StringIO()
        with patch("sys.argv", ["rt_compare", "-", "--json"]), contextlib.redirect_stdout(out):
            with patch("sys.stdin", io.StringIO(json.dumps(rt.example()))):
                rt.main()
            with patch("sys.stdin", io.StringIO('{"runs": [], "runs": []}')), \
                    contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit) as exc:
                rt.main()
        self.assertEqual(exc.exception.code, 2)
        self.assertEqual(json.loads(out.getvalue())["recommendation"], "simulation_only")


if __name__ == "__main__":
    unittest.main()
