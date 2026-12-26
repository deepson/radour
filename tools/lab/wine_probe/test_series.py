#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Test series.py using synthetic reports without any plugin, Wine, DAW or external programs."""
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

spec = importlib.util.spec_from_file_location("series", Path(__file__).with_name("series.py"))
series = importlib.util.module_from_spec(spec)
spec.loader.exec_module(series)
WORK = None

PCM = "ab722385ae2c6984b0cfe35c31856ffe2120e70dbff1f99994559b174ed8b211"
STATE = "6e5266036b5a2f36b23d00e6b19b055e3a48cb90b8c6993db6ed1b9e33707d2f"
SCHED = {"policy": "OTHER", "raw_policy": 0, "nice": 0, "priority": 0, "allowed_cpus": 4}


def save(path, data):
    path.write_text(json.dumps(data), encoding="utf-8")


def stats(base, worst=None):
    return {"p50": base, "p95": base, "p99": base, "p999": worst or base, "max": worst or base}


def raw(block, seed):
    worst = block * 10**9 // 48000 + 1
    return {"schema": 1, "backend": "yabridge", "sample_rate": 48000, "block_size": block, "instances": 4,
            "cycles": 128, "deadline_misses": 1, "budget_floor_ns": worst - 1, "caller_cpu_ns": 200000 + seed,
            "dropped": 0, "xruns": None, "gui": False, "scheduler_before": SCHED, "scheduler_after": SCHED,
            "wake": stats(1000), "processing": stats(3000, worst - 1000), "finish": stats(4000, worst),
            "finish_ns": [[4000, 127], [worst, 1]], "state_sha256": STATE, "restored_sha256": STATE,
            "pcm_sha256": PCM if block == 128 else series.reference(block, 128)["pcm_sha256"]}


def synthetic_log(mode, counts):
    fields = {"plugin": "/probe/fixture/Gain.dll", "library": "/runtime/yabridge/libyabridge-vst2.so",
              "host": "/runtime/yabridge/yabridge-host.exe", "plugin type": "VST2", "realtime": "no",
              "hosting mode": series.MODES[mode]}
    text = [f"11:22:33 [Gain-{n}] {key}:   '{v}'" for n in range(8) for key, v in fields.items()]
    return "\n".join(text + ["LAB_WINDOW_BEGIN", "LAB_WINDOW_END", "LAB_OBSERVER " + json.dumps(counts)]) + "\n"


def make_report(root, order="AB", block=128, seed=10, empty=False):
    root.mkdir()
    data = {"schema": 1, "executed": True, "runtime_files": 1808, "runtime_sha256": series.PINNED_RUNTIME,
            "packages": series.PACKAGES, "xvfb_sha256": "a" * 64, "sample_rate": 48000, "cycles": 128,
            "source_sha256": {file: "b" * 64 for file in ("gain.c", "host.cc", "build.py", "observer.py")},
            "fixture_sha256": {"Gain64.dll": series.PINNED_GAIN, "probe-yabridge": "c" * 64},
            "native_control": {"case": [48000, block, 4, 128], "policy": SCHED,
                               "pcm_sha256": series.reference(block, 128)["pcm_sha256"]},
            "block_size": block, "instances": 4, "series": [], "runs": []}
    for slot, letter in enumerate(order, 1):
        mode = "isolated" if letter == "A" else "shared"
        data["series"].append([1, slot, mode])
        n = 4 if letter == "A" else 1
        readings = [] if empty else [{"hosts": n, "pss_kib": 1000*n + i, "inaccessible": 0} for i in range(6)]
        prefix = root / f"01-{slot}-{mode}"
        report = raw(block, seed + slot)
        save(prefix.with_suffix(".json"), report)
        prefix.with_suffix(".log").write_text(synthetic_log(mode, readings))
        data["runs"].append({"pair": 1, "order": slot, "confirmed_mode": mode, "instance_records": 8,
                             "reported_realtime": {"no": 8}, "samples": len(readings),
                             "hosts_min": None if empty else n, "hosts_max": None if empty else n,
                             "host_count_confirmed": not empty, "pss_samples": len(readings),
                             "inaccessible_max": None if empty else 0,
                             "hosts_pss_peak_kib": None if empty else 1000 * n + 5,
                             "p999_ns": report["finish"]["p999"],
                             **{k: report[k] for k in ("deadline_misses", "caller_cpu_ns", "pcm_sha256",
                                                       "state_sha256", "scheduler_before", "scheduler_after")}})
    save(root / "report.json", data)
    return data


class SeriesTest(unittest.TestCase):
    def setUp(self):
        if WORK is None:
            self.skipTest("use --work in a private scratch directory")
        folder = tempfile.TemporaryDirectory(dir=WORK, prefix="lab-series-")
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.ab = self.root / "ab"
        self.report = make_report(self.ab)
        self.raw = self.ab / "01-1-isolated.json"
        self.log = self.raw.with_suffix(".log")

    def test_control_digests_and_deadline(self):
        self.assertEqual(series.reference(128, 128), {"pcm_sha256": PCM, "state_sha256": STATE})
        data = series.analyze([self.ab])
        group = data["groups"][0]
        self.assertFalse(data["auto_grouping_allowed"])
        self.assertFalse(group["sample_sufficient"])
        self.assertEqual(group["median_paired_delta_shared_minus_isolated"]["hosts_pss_peak_kib"], -3000)
        self.assertEqual(group["runs"][0]["finish_ns"]["p999"], 2666667)
        self.assertEqual(group["runs"][0]["deadline_misses"], 1)
        self.assertTrue({"few_pairs", "order", "tail", "duration", "deadline", "caller_rt"} <= group["limitations"].keys())
        self.assertIn("Автоматическая группировка запрещена", series.markdown(data))

    def test_orders_and_mixed_blocks(self):
        ba = self.root / "ba"
        larger = self.root / "larger"
        make_report(ba, order="BA", seed=50)
        make_report(larger, block=256)
        groups = series.analyze([self.ab / "report.json", ba, larger])["groups"]
        self.assertEqual([g["pairs"] for g in groups], [2, 1])
        self.assertEqual([groups[0][k] for k in ("AB", "BA")], [1, 1])
        self.assertNotIn("order", groups[0]["limitations"])
        with self.assertRaises(ValueError):
            series.analyze([ba, self.ab, ba])

    def test_observer_revisions_do_not_pool(self):
        other = self.root / "other"
        data = make_report(other, seed=80)
        data["source_sha256"]["observer.py"] = "d" * 64
        save(other / "report.json", data)
        result = series.analyze([self.ab, other])
        self.assertEqual(len(result["groups"]), 2)
        self.assertNotEqual(*[g["build_sha256"] for g in result["groups"]])
        self.assertIn("Разные отпечатки", series.markdown(result))

    def test_incomplete_pss_is_not_a_comparison(self):
        text = self.log.read_text().replace('"inaccessible": 0', '"inaccessible": 1', 1)
        self.log.write_text(text)
        self.report["runs"][0]["inaccessible_max"] = 1
        save(self.ab / "report.json", self.report)
        group = series.analyze([self.ab])["groups"][0]
        self.assertIn("pss", group["limitations"])
        self.assertIsNone(group["median_paired_delta_shared_minus_isolated"]["hosts_pss_peak_kib"])

    def test_summary_cannot_override_raw_evidence(self):
        for key, value in (("confirmed_mode", "shared"), ("hosts_pss_peak_kib", 1), ("p999_ns", 1),
                           ("reported_realtime", {"yes": 8}), ("host_count_confirmed", False),
                           ("scheduler_after", {**SCHED, "nice": 1})):
            with self.subTest(key=key):
                item = json.loads(json.dumps(self.report))
                item["runs"][0][key] = value
                save(self.ab / "report.json", item)
                with self.assertRaises(ValueError):
                    series.analyze([self.ab])

    def test_independent_signal_and_statistics(self):
        for key, value in (("restored_sha256", "0"*64), ("pcm_sha256", "0"*64), ("state_sha256", "1"*64),
                           ("finish", stats(200)), ("finish_ns", [[4000, 126], [2666667, 1]]),
                           ("processing", stats(200, 3000000)), ("deadline_misses", 0), ("xruns", 0),
                           ("scheduler_before", {**SCHED, "priority": 1}), ("dropped", False)):
            with self.subTest(key=key):
                row = raw(128, 11)
                row[key] = value
                if key == "state_sha256":
                    row["restored_sha256"] = value
                with self.assertRaises(ValueError):
                    series.audio(row, 128, 128)

    def test_scheduler_change_and_missing_processing(self):
        row = raw(128, 11)
        row["scheduler_after"] = {**SCHED, "nice": 1}
        self.report["runs"][0]["scheduler_after"] = row["scheduler_after"]
        del row["processing"]
        save(self.raw, row)
        save(self.ab / "report.json", self.report)
        g = series.analyze([self.ab])["groups"][0]
        self.assertFalse(g["scheduler_constant"])
        self.assertIn("processing", g["limitations"])
        self.assertIsNone(g["median_paired_delta_shared_minus_isolated"]["processing_p999_ns"])

    def test_empty_observations(self):
        other = self.root / "empty"
        make_report(other, empty=True)
        g = series.analyze([other])["groups"][0]
        self.assertIn("hosts", g["limitations"])
        self.assertIn("pss", g["limitations"])
        self.assertIsNone(g["median_paired_delta_shared_minus_isolated"]["hosts_pss_peak_kib"])

    def test_log_cannot_change_plugin_group_or_pss(self):
        text = self.log.read_text()
        for key, value in (("individually", 'plugin group ""'), ("4005", "5005"), ("Gain.dll", "Foo.dll"),
                           ("LAB_WINDOW_BEGIN", "LAB_WINDOW_END"), ("Gain-7", "Gain-6")):
            with self.subTest(key=key):
                self.log.write_text(text.replace(key, value))
                with self.assertRaises(ValueError):
                    series.analyze([self.ab])

    def test_incomplete_pair_invalid_order_unexecuted(self):
        for key, value in (("runs", self.report["runs"][:1]), ("series", self.report["series"][::-1]),
                           ("executed", False), ("executed", 1), ("runtime_sha256", "0"*64)):
            with self.subTest(key=key):
                save(self.ab / "report.json", {**self.report, key: value})
                with self.assertRaises(ValueError):
                    series.analyze([self.ab])

    def test_reject_symlink_and_duplicate_keys(self):
        self.raw.write_text('{"backend":"yabridge","backend":"other"}')
        with self.assertRaises(ValueError):
            series.analyze([self.ab])
        alias = self.ab / "alias"
        alias.symlink_to(self.raw)
        with self.assertRaises(ValueError):
            series.read(alias)

    def test_cli_writes_both_formats_and_protects_existing_output(self):
        out = self.root / "out"
        argv = ["series.py", str(self.ab), "--format", "json", "--out", str(out)]
        with patch.object(sys, "argv", argv), redirect_stdout(io.StringIO()) as stdout:
            series.main()
            self.assertEqual(stdout.getvalue(), (out / "series.json").read_text())
            self.assertIn("Завершение", (out / "series.md").read_text())
            with self.assertRaises(FileExistsError):
                series.main()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--work", type=Path, required=True)
    WORK = parser.parse_args().work.resolve(strict=True)
    unittest.main(argv=[__file__], verbosity=2)
