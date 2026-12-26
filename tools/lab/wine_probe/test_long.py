#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Synthetic long runs, real report verification, no external process or compiler."""
import argparse
import gzip
import importlib.util
import json
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch


def module(name):
    spec = importlib.util.spec_from_file_location(name, Path(__file__).with_name(name + ".py"))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


runner = module("runner")
observer = module("observer")
series = module("series")
build = module("build")
fixture = module("test_series")
WORK = None


def fake_host(block, cycles, seed):
    data = fixture.raw(block, seed)
    data.update(cycles=cycles, **series.reference(block, cycles))
    data["finish_ns"][0][1] = cycles - 1
    for metric in ("processing", "finish"):
        data[metric]["p999"] = data[metric]["p50"]
    return json.dumps(data).encode()


class LongTest(unittest.TestCase):
    def setUp(self):
        if WORK is None:
            self.skipTest("supply --work")
        temp = tempfile.TemporaryDirectory(dir=WORK, prefix="lab-long-")
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)

    def test_explicit_bounds_and_ceil(self):
        for block, cycles in [(64, 225000), (128, 112500), (256, 56250)]:
            self.assertEqual(runner.workload(block), 128)
            for seconds in (300, 301, 600):
                size = runner.workload(block, long_seconds=seconds)
                self.assertEqual(size, (cycles * seconds + 299) // 300)
                args = runner.sandbox(self.root, "shared", block, size, seconds)
                self.assertEqual(observer.workload(args[-3:]), (block, size))
                self.assertNotIn("--bind", args)
                self.assertIn("--unshare-all", args)
                self.assertEqual(args[:args.index("--")],
                                 runner.sandbox(self.root, "shared", block, 128)[:args.index("--")])
        for seconds in (299, 601, True, 300.0):
            with self.assertRaises(ValueError):
                runner.workload(128, long_seconds=seconds)
        with self.assertRaises(ValueError):
            runner.workload(64, 128, 300)
        with self.assertRaises(ValueError):
            runner.sandbox(self.root, "isolated", 256, 56249, 300)
        for args in (["64", "225000"], ["64", "225000", "301"], ["64", "224250", "299"],
                     ["64", "450750", "601"], ["64", "128", "300", "extra"]):
            with self.assertRaises(ValueError):
                observer.workload(args)

    def test_long_pair_roundtrip(self):
        out = self.root / "results"
        studio = self.root / "studio"
        studio.mkdir()
        block, seconds, cycles = 256, 301, 56438
        meta = {"sha256": {"Gain64.dll": runner.GAIN_SHA, "probe-yabridge": "c" * 64},
                "runs": [{"case": [48000, block, 4, 128], "pcm_sha256": series.reference(block, 128)["pcm_sha256"],
                          "policy": fixture.SCHED}]}

        def fake_process(cmd, **kwargs):
            self.assertEqual(kwargs["timeout"], seconds + runner.TIMEOUT)
            self.assertEqual(cmd[-3:], ["256", "56438", "301"])
            mode = "shared" if any(v.endswith("shared.toml") for v in cmd) else "isolated"
            n = 1 if mode == "shared" else 4
            samples = [{"hosts": n, "pss_kib": n * 1000, "inaccessible": 0}] * 4000
            kwargs["stderr"].write(fixture.synthetic_log(mode, samples).encode())
            return subprocess.CompletedProcess(cmd, 0, stdout=fake_host(block, cycles, n))

        with patch.object(runner, "stage"), patch.object(runner, "runtime", return_value=1808), \
                patch.object(runner, "controls", return_value=(build, meta)), \
                patch.object(runner.subprocess, "run", side_effect=fake_process) as fake:
            runner.runner(studio, None, out, execute=True,
                          block_size=block, long_seconds=seconds, pairs=1, order="BA")
            self.assertEqual(fake.call_count, 2)
        self.assertEqual(len(list(out.glob("*.gz"))), 4)
        self.assertFalse(any(out.glob("*.log")))
        g = series.analyze([out])["groups"][0]
        self.assertGreaterEqual(g["seconds_per_run"], seconds)
        self.assertNotIn("duration", g["limitations"])
        self.assertEqual(g["runs"][0]["finish_ns"]["p999"], 4000)
        self.assertEqual(g["runs"][0]["deadline_misses"], 1)
        self.assertEqual(g["runs"][0]["pss_samples"], 4000)
        self.assertFalse(g["sample_sufficient"])
        info = json.loads((out / "report.json").read_text())
        for key, value in [("long_seconds", 300), ("cycles", 56437), ("sidecar_compression", "none"),
                           ("timeout_seconds", 150)]:
            fixture.save(out / "report.json", {**info, key: value})
            with self.assertRaises(ValueError):
                series.analyze([out])

    def test_corrupt_or_unbounded_archive(self):
        for payload in (b"{}", gzip.compress(b"{}")[:-3], gzip.compress(b"0" * (16 * 1024**2 + 1))):
            with self.assertRaises(ValueError):
                series.unpack(payload, True)

    def test_exact_maximum_histogram_storage(self):
        # 600 s at 64 frames, every cycle in a distinct bucket. Only the gzip
        # sidecar reaches disk. Force payload size above the old 4 MiB limit.
        cycles = runner.workload(64, long_seconds=600)
        body = bytearray(b'{"finish_ns":[')
        for i in range(cycles):
            body.extend(f"[{10_000_000 + i},1],".encode())
        body[-1:] = b"]}"
        self.assertGreater(len(body), 4 * 1024**2)
        runner.sidecar(self.root / "large.json", body, True)
        payload = series.read(self.root / "large.json.gz")
        self.assertLess(len(payload), 2 * 1024**2)
        self.assertEqual(series.unpack(payload, True), body)

    def test_sample_threshold_does_not_authorize_grouping(self):
        source = self.root / "source"
        fixture.make_report(source)
        data = series.analyze([source])
        pair = data["groups"][0]["runs"]
        rows = []
        for i in range(5):
            for item in (pair if i % 2 == 0 else pair[::-1]):
                rows.append({**item, "samples": 3000, "pss_samples": 3000})
        g = series.group(128, 112500, rows)
        self.assertTrue(g["sample_sufficient"])
        self.assertIn("caller_rt", g["limitations"])
        self.assertNotIn("duration", g["limitations"])
        self.assertFalse(series.group(128, 112500, rows[:8])["sample_sufficient"])
        g["build_sha256"] = data["groups"][0]["build_sha256"]
        data.update(sample_sufficient=True, groups=[g])
        self.assertFalse(data["auto_grouping_allowed"])
        self.assertIn("Автоматическая группировка запрещена", series.markdown(data))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--work", type=Path, required=True)
    WORK = parser.parse_args().work.resolve(strict=True)
    unittest.main(argv=[__file__], verbosity=2)
