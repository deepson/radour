#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Synthetic scheduler reports only. No transport, Wine or live process access."""
import argparse
from contextlib import redirect_stdout
import importlib.util
import io
import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch


def module(name):
    spec = importlib.util.spec_from_file_location(name, Path(__file__).with_name(name + ".py"))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


report = module("sched_report")
fixture = module("test_series")
WORK = None


def policy(name, threads):
    return {"policy": name, "threads": threads, "priority": 20 if name in ("FIFO", "RR") else 0,
            "nice": 0, "raw_policy": {"OTHER": 0, "FIFO": 1, "RR": 2, "DEADLINE": 6, "EXT": 7}[name]}


def snapshot(processes=4):
    return {"phase": "after_warmup", "unreadable_maps": 0,
            "loader": {"processes": 1, "missed": 0, "groups": [policy("OTHER", 2)]},
            "hosts": {"processes": processes, "missed": 0, "groups": [policy("OTHER", 2), policy("FIFO", 4)]}}


def pair(root, pss, seed, modify=None, order="AB"):
    data = fixture.make_report(root, order=order, seed=seed, empty=not pss)
    data["observation"] = {"pss": pss, "thread_snapshot": True}
    for item in data["runs"]:
        mode = item["confirmed_mode"]
        sample = snapshot(4 if mode == "isolated" else 1)
        if modify:
            modify(sample)
        item["thread_snapshot"] = sample
        path = root / f"01-{item['order']}-{mode}.log"
        text = path.read_text().replace("LAB_WINDOW_BEGIN", "LAB_SNAPSHOT_READY\nLAB_WINDOW_BEGIN")
        if not pss:
            text += "LAB_PSS_DISABLED\n"
        path.write_text(text + "LAB_SCHEDULER " + json.dumps(sample) + "\n")
    fixture.save(root / "report.json", data)


class TestSchedulerReport(unittest.TestCase):
    def setUp(self):
        if WORK is None:
            self.skipTest("supply --work")
        directory = tempfile.TemporaryDirectory(dir=WORK, prefix="lab-sched-")
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.on, self.off = self.root / "on", self.root / "off"

    def test_exact_and_bounded_host_evidence(self):
        data = snapshot()
        self.assertEqual(report.role_evidence(data, "hosts", "isolated")["rt_process_range"], [2, 4])
        self.assertEqual(report.role_evidence(data, "loader", "isolated")["rt_process_range"], [0, 0])
        for groups, bounds in [([policy("RR", 8)], [4, 4]),
                               ([policy("OTHER", 10), policy("DEADLINE", 1)], [1, 1]),
                               ([policy("OTHER", 8)], [0, 0]), ([policy("EXT", 4)], None)]:
            data["hosts"]["groups"] = groups
            self.assertEqual(report.role_evidence(data, "hosts", "isolated")["rt_process_range"], bounds)
        self.assertEqual(report.role_evidence(snapshot(), "hosts", "shared")["rt_process_range"], None)

    def test_no_invented_zeroes_for_incomplete_snapshot(self):
        data = snapshot()
        data["hosts"]["missed"] = 1
        evidence = report.role_evidence(data, "hosts", "isolated")
        self.assertEqual(evidence["rt_threads"], 4)
        self.assertIsNone(evidence["rt_process_range"])
        self.assertIsNone(report.role_evidence(None, "loader", "shared"))
        fixture.make_report(self.off)
        result = report.analyze([self.off])
        self.assertIsNone(result["groups"][0]["runs"][0]["roles"]["hosts"])
        self.assertTrue(all(c["excluded"] for c in result["observation_control"]))

    def test_jitter_and_fractional_deadline(self):
        pair(self.on, True, 0)
        pair(self.off, False, 12)
        outputs = report.analyze([self.on, self.off / "report.json"])
        self.assertFalse(outputs["auto_grouping_allowed"])
        row = outputs["groups"][0]["runs"][0]
        self.assertEqual(row["min_slack_ns"], -1)
        self.assertEqual(row["deadline_misses"], 1)
        self.assertEqual(row["timing_ns"]["wake"]["spread"], 0)
        self.assertEqual(row["timing_ns"]["finish"]["spread"], 2666667 - 4000)
        self.assertFalse(row["caller_rt_at_both_boundaries"])
        self.assertEqual(len(outputs["observation_control"]), 2)
        for ctrl in outputs["observation_control"]:
            self.assertEqual(ctrl["excluded"], [])
            self.assertEqual(set(ctrl["on_minus_off"].values()), {0})
        self.assertIn("2–4", report.markdown(outputs))

    def test_different_order_or_policy_invalidates_control(self):
        pair(self.on, True, 0)
        pair(self.off, False, 12, order="BA")
        second = self.root / "different"
        pair(second, False, 12, modify=lambda s: s["hosts"]["groups"][1].update(priority=42))
        for path in (self.off, second):
            result = report.analyze([self.on, path])
            for ctrl in result["observation_control"]:
                self.assertIsNone(ctrl["on_minus_off"])
                self.assertTrue(ctrl["excluded"])

    def test_on_minus_off_sign_and_slack(self):
        pair(self.on, True, 0)
        pair(self.off, False, 12)
        path = self.on / "01-1-isolated.json"
        data = json.loads(path.read_text())
        data["finish_ns"][-1][0] += 500
        for key in ("p999", "max"):
            data["finish"][key] += 500
            data["wake"][key] += 500
        fixture.save(path, data)
        path = self.on / "report.json"
        data = json.loads(path.read_text())
        data["runs"][0]["p999_ns"] += 500
        fixture.save(path, data)
        result = report.analyze([self.on, self.off])
        diff = {row["mode"]: row["on_minus_off"] for row in result["observation_control"]}
        self.assertEqual(diff["isolated"]["finish_p999_ns"], 500)
        self.assertEqual(diff["isolated"]["wake_spread_ns"], 500)
        self.assertEqual(diff["isolated"]["processing_p999_ns"], 0)
        self.assertEqual(diff["shared"]["finish_p999_ns"], 0)
        self.assertEqual(min(g["min_slack_ns"] for g in result["groups"]), -501)

    def test_partial_process_visibility(self):
        pair(self.on, True, 0)
        pair(self.off, False, 12, modify=lambda s: s.update(unreadable_maps=1))
        result = report.analyze([self.on, self.off])
        for ctrl in result["observation_control"]:
            self.assertIsNone(ctrl["on_minus_off"])
        self.assertIn("Не все карты".lower(), report.markdown(result).lower())

    def test_reject_modified_summary_or_sidecar(self):
        pair(self.on, True, 0)
        verified = report.series.analyze([self.on])
        g = verified["groups"][0]
        row = g["runs"][0]
        path = self.on / row["file"]
        path.write_bytes(path.read_bytes() + b"\n")
        with self.assertRaises(ValueError):
            report.analyze_run(row, self.on, g["budget_floor_ns"])
        summary = json.loads((self.on / "report.json").read_text())
        summary["runs"][0]["thread_snapshot"]["loader"]["groups"][0]["threads"] = 10
        fixture.save(self.on / "report.json", summary)
        with self.assertRaises(ValueError):
            report.analyze([self.on])

    def test_write_once(self):
        pair(self.on, True, 0)
        out = self.root / "output"
        with patch.object(sys, "argv", ["sched_report", str(self.on), "--out", str(out)]), \
                redirect_stdout(io.StringIO()) as stdout:
            report.main()
            self.assertEqual(stdout.getvalue(), (out / "sched-report.md").read_text())
            self.assertIn("observation_control", json.loads((out / "sched-report.json").read_text()))
            with self.assertRaises(FileExistsError):
                report.main()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--work", type=Path, required=True)
    WORK = parser.parse_args().work.resolve(strict=True)
    unittest.main(argv=[__file__], verbosity=2)
