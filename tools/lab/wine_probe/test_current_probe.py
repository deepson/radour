#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Synthetic Windows-3 ABBA tests. No compiler, Wine, bwrap, audio or real /proc needed."""
import argparse
import importlib.util
import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location("current", Path(__file__).with_name("current_probe.py"))
probe = importlib.util.module_from_spec(spec)
spec.loader.exec_module(probe)
WORK = None

POLICY = {"policy": "OTHER", "raw_policy": 0, "nice": 0, "priority": 0, "allowed_cpus": 4}


def synthetic_stage(studio, xvfb, temp):
    return object(), {**probe.settings(), "executed": False, "runs": [],
                      "fixture_sha256": {"Gain64.dll": probe.runner.GAIN_SHA},
                      "native_control": {"case": [48000, 128, 4, 128], "policy": POLICY,
                                         "pcm_sha256": probe.series.reference(128, 128)["pcm_sha256"]}}


def logs(mode, pair, slot, skip=False):
    n = 4 if mode == "isolated" else 1
    fields = {"plugin": "/probe/fixture/Gain.dll", "library": "/runtime/yabridge/libyabridge-vst2.so",
              "host": "/runtime/yabridge/yabridge-host.exe", "plugin type": "VST2", "realtime": "no",
              "wine version": "11.22 (Staging)", "hosting mode": probe.runner.HOSTING[mode]}
    lines = []
    for i in range(8):
        prefix = f"01:02:03 [Gain-{pair}{slot}{i}] "
        lines.append(prefix + "Initializing yabridge version " + probe.VERSION)
        lines.extend(prefix + f"{k}:   '{v}'" for k, v in fields.items())
        if not i or mode == "isolated":
            lines.append(prefix + "[Wine STDERR] Initializing yabridge host version " + probe.VERSION)

    def role(count):
        return {"processes": count, "missed": 0,
                "groups": [{"policy": "OTHER", "raw_policy": 0, "priority": 0, "nice": 0, "threads": 2 * count}]}

    snap = {"phase": "after_warmup", "unreadable_maps": 0, "loader": role(1), "hosts": role(n)}
    samples = [{"hosts": n, "inaccessible": 0, "pss_kib": n * 1000, "rss_kib": n * 2000}] * 300
    if skip:
        samples[0] = {"hosts": n, "inaccessible": 1, "pss_kib": None, "rss_kib": None}
    lines.extend(["LAB_SNAPSHOT_READY", "LAB_WINDOW_BEGIN", "LAB_WINDOW_END",
                  "LAB_SCHEDULER " + json.dumps(snap), "LAB_OBSERVER " + json.dumps(samples)])
    return "\n".join(lines) + "\n"


def sidecars(temp, out, build, pair, slot, mode, block, cycles, *, thread_snapshot):
    if (block, cycles, thread_snapshot) != (128, 10000, True):
        raise AssertionError("incorrect workload")
    shared = mode == "shared"
    wake = 300 if shared else 100
    processing = 2500 if shared else 3000
    finish = wake + processing

    def times(value, worst):
        return {"p50": value, "p95": value, "p99": value, "p999": value, "max": worst}

    hashes = probe.series.reference(block, cycles)
    data = {"schema": 1, "backend": "yabridge", "sample_rate": 48000, "block_size": block, "instances": 4,
            "cycles": cycles, "deadline_misses": 1, "budget_floor_ns": 2666666, "caller_cpu_ns": 200000 + pair,
            "dropped": 0, "xruns": None, "gui": False, "scheduler_before": POLICY, "scheduler_after": POLICY,
            "wake": times(wake, wake), "processing": times(processing, 2666667 - wake),
            "finish": times(finish, 2666667), "finish_ns": [[finish, 9998], [2666666, 1], [2666667, 1]],
            "restored_sha256": hashes["state_sha256"], **hashes}
    text = logs(mode, pair, slot)
    base = out / f"{pair:02d}-{slot}-{mode}"
    base.with_suffix(".json").write_bytes(probe.encode(data))
    base.with_suffix(".log").write_text(text)
    return {"pair": pair, "order": slot, "p999_ns": finish,
            **probe.runner.verify_mode(text, mode), **probe.runner.observations(text, mode, thread_snapshot=True),
            **{k: data[k] for k in ("deadline_misses", "caller_cpu_ns", "pcm_sha256", "state_sha256",
                                     "scheduler_before", "scheduler_after")}}


class CurrentTest(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory(dir=WORK, prefix="synthetic-current-")
        self.addCleanup(work.cleanup)
        self.root = Path(work.name).resolve()
        self.studio = self.root / "studio"
        self.studio.mkdir()
        self.out = self.root / "results"

    def simulate(self, execute=True):
        with patch.object(probe, "stage", side_effect=synthetic_stage), \
             patch.object(probe.runner, "run_one", side_effect=sidecars) as run:
            result = probe.run(self.studio, self.root / "unused", self.out, execute)
            self.assertEqual(run.call_count, 4 if execute else 0)
            return result

    def test_dry(self):
        self.assertFalse(self.simulate(False)["executed"])
        self.assertEqual(list(self.out.iterdir()), [self.out / "report.json"])
        with self.assertRaises(ValueError):
            probe.verify(self.out)

    def test_comparison(self):
        result = self.simulate()
        self.assertTrue(result["hosts_confirmed"] and result["memory_complete"])
        self.assertFalse(result["auto_grouping_allowed"] or result["timing_sample_sufficient"])
        self.assertEqual(result["median_paired_delta_shared_minus_isolated"],
                         {"processing_p999_ns": -500, "wake_p999_ns": 200, "finish_p999_ns": -300,
                          "hosts_pss_peak_kib": -3000, "hosts_rss_peak_kib": -6000})
        self.assertEqual(result["modes"]["isolated"]["deadline_misses"], 2)
        self.assertEqual(result["modes"]["shared"]["blocks"], 20000)
        report = json.loads((self.out / "report.json").read_bytes())
        self.assertEqual([x["expected_hosts"] for x in report["runs"]], [4, 1, 1, 4])
        self.assertEqual([x["host_init_records"] for x in report["runs"]], [8, 1, 1, 8])
        self.assertEqual(probe.verify(self.out), result)

    def test_bad_audio_and_deadline(self):
        self.simulate()
        path = self.out / "01-1-isolated.json"
        original = json.loads(path.read_bytes())
        for key, wrong in (("pcm_sha256", "f" * 64), ("restored_sha256", "0" * 64),
                           ("deadline_misses", 2), ("cycles", 9999), ("block_size", 64),
                           ("processing", dict(original["processing"], p999=100))):
            with self.subTest(key=key):
                path.write_bytes(probe.encode(dict(original, **{key: wrong})))
                with self.assertRaises(ValueError):
                    probe.verify(self.out)

    def test_missing_memory(self):
        self.simulate()
        report = json.loads((self.out / "report.json").read_bytes())
        row = report["runs"][0]
        text = logs("isolated", 1, 1, True)
        (self.out / "01-1-isolated.log").write_text(text)
        row.update(probe.runner.observations(text, "isolated", thread_snapshot=True))
        report["runs"][0] = probe.checked_run(self.out, row, 1, 1, "isolated")
        result = probe.validate(self.out, report)
        self.assertFalse(result["memory_complete"])
        self.assertIsNone(result["modes"]["isolated"]["peak_kib_by_run"]["pss"])
        self.assertIsNone(result["median_paired_delta_shared_minus_isolated"]["hosts_rss_peak_kib"])

    def test_revision_and_log_mismatch(self):
        self.simulate()
        path = self.out / "02-1-shared.log"
        text = path.read_text()
        for before, after in ((probe.VERSION, "5.1.1"), ("11.22 (Staging)", "other"),
                              ("plugin group", "incorrect"), ('"rss_kib": 2000', '"rss_kib": 50')):
            with self.subTest(before=before):
                path.write_text(text.replace(before, after, 1))
                with self.assertRaises(ValueError):
                    probe.verify(self.out)
        path.write_text(text)
        (self.out / "comparison.json").write_text("{}")
        with self.assertRaises(ValueError):
            probe.verify(self.out)

    def test_old_runtime_and_output(self):
        path = self.studio / "share/dawlab/runtime.json"
        path.parent.mkdir(parents=True)
        path.write_text("{}")
        with self.assertRaisesRegex(ValueError, "windows-3"):
            probe.stage(self.studio, self.root / "unused", self.root)
        with self.assertRaises(ValueError):
            probe.run(self.studio, self.root / "unused", self.studio / "nested")
        self.assertFalse((self.studio / "nested").exists())

    def test_rollup(self):
        namespace = {"__name__": "synthetic"}
        exec(probe.observer_bytes(), namespace)
        for pid in ("1", "2", "3"):
            folder = self.root / pid
            folder.mkdir()
            marker = namespace["MODULE"] if pid != "3" else "/unrelated"
            (folder / "maps").write_text("start-end r-xp 0 00:01 1 " + marker + "\n")
            (folder / "smaps_rollup").write_bytes(b"Rss: 200 kB\nPss: 85 kB\nPss_Dirty: 60 kB\n")
        self.assertEqual(namespace["sample"](self.root),
                         {"hosts": 2, "pss_kib": 170, "rss_kib": 400, "inaccessible": 0})
        (self.root / "1/smaps_rollup").write_text("Pss: 85 kB\n")
        sample = namespace["sample"](self.root)
        self.assertIsNone(sample["pss_kib"])
        self.assertIsNone(sample["rss_kib"])


if __name__ == "__main__":
    cli = argparse.ArgumentParser(add_help=False)
    cli.add_argument("--work", type=Path)
    options, rest = cli.parse_known_args()
    WORK = options.work
    unittest.main(argv=[sys.argv[0], *rest])
