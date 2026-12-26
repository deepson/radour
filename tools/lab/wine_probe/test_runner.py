#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Synthetic runner checks. No external program is invoked."""
import argparse
import importlib.util
import json
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch


def sibling(name):
    spec = importlib.util.spec_from_file_location(name, Path(__file__).with_name(name + ".py"))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


runner = sibling("runner")
observer = sibling("observer")
WORK = None


def synthetic(mode, count=8):
    fields = {"plugin": "/probe/fixture/Gain.dll", "host": "/runtime/yabridge/yabridge-host.exe",
              "library": "/runtime/yabridge/libyabridge-vst2.so", "plugin type": "VST2", "realtime": "no",
              "hosting mode": runner.HOSTING[mode]}
    return "\n".join(f"12:34:56 [Gain-{n}] {key}:  '{value}'" for n in range(count) for key, value in fields.items())


class TestRunner(unittest.TestCase):
    def test_pinned_sources_match_reviewed_tree(self):
        for name, digest in runner.SOURCES.items():
            with self.subTest(name=name):
                self.assertEqual(runner.sha(runner.HERE / name), digest)
        self.assertEqual(runner.sha(runner.HERE.parents[2] / runner.HEADER), runner.HEADER_SHA)

    def work(self):
        if WORK is None:
            self.skipTest("use --work inside a private staging directory")
        folder = tempfile.TemporaryDirectory(dir=WORK, prefix="synthetic-")
        self.addCleanup(folder.cleanup)
        return Path(folder.name)

    def test_order_and_fixed_measurement(self):
        series = list(runner.sequence("AB", 2))
        self.assertEqual(series, [(1, 1, "isolated"), (1, 2, "shared"),
                                  (2, 1, "shared"), (2, 2, "isolated")])
        self.assertEqual(list(runner.sequence("BA", 1))[0], (1, 1, "shared"))
        for block, cycles in [(32, 128), (128, 127), (128, 10001)]:
            with self.assertRaises(ValueError):
                runner.sandbox(Path("/tmp/example"), "shared", block, cycles)
        for order, pairs in [("AA", 1), ("BA", 0), ("AB", 6)]:
            with self.assertRaises(ValueError):
                runner.runner(None, None, None, pairs=pairs, order=order)

    def test_mode_requires_all_instances_and_rejects_empty_group(self):
        for mode, other in [("isolated", "shared"), ("shared", "isolated")]:
            log = synthetic(mode)
            self.assertEqual(runner.verify_mode(log, mode)["instance_records"], 8)
            for changed in (synthetic(mode, 7), synthetic(other),
                            log.replace(runner.HOSTING[mode], 'plugin group "", 64-bit', 1),
                            log.replace("Gain.dll", "Unrelated.dll", 1), log.replace("Gain-7", "Gain-6")):
                with self.assertRaises(ValueError):
                    runner.verify_mode(changed, mode)

    def test_stage_accepts_only_pinned_versions(self):
        root = self.work()
        item = root / "payload"
        item.write_bytes(b"synthetic component")
        check = runner.sha(item)
        runner.stage(item, root / "saved", check)
        item.write_bytes(b"changed")
        with self.assertRaises(ValueError):
            runner.stage(item, root / "rejected", check)
        alias = root / "alias"
        alias.symlink_to(item)
        with self.assertRaises(ValueError):
            runner.stage(alias, root / "rejected2", runner.sha(item))

    def test_mtree_path_and_alias(self):
        wine, bridge, ctl = runner.PACKAGES
        table = {(wine, "bin/wine"): {"sha256digest": "A"}, (wine, "bin/wineboot"): {"link": "wine"},
                 (wine, "bin/wineserver"): {"sha256digest": "B"},
                 (bridge, "lib/libyabridge-vst2.so"): {"sha256digest": "C"},
                 (ctl, "bin/yabridgectl"): {"sha256digest": "D"}}
        self.assertEqual(runner.source_sha(table, "runtime/wine/bin/wineboot"), "A")
        self.assertEqual(runner.source_sha(table, "runtime/wine/bin/wineserver"), "B")
        self.assertEqual(runner.source_sha(table, "runtime/yabridge/libyabridge-vst2.so"), "C")
        self.assertEqual(runner.source_sha(table, "runtime/yabridge/yabridgectl"), "D")
        with self.assertRaises(KeyError):
            runner.source_sha(table, "runtime/wine/bin/unknown")

    def test_bwrap_never_reads_an_external_plan(self):
        temp = self.work()
        (temp / "plan.json").write_text('{"argv":["bad-command"]}')
        args = runner.sandbox(temp, "isolated", 256, 10000)
        self.assertEqual(args[0], "/usr/bin/bwrap")
        self.assertTrue({"--unshare-all", "--die-with-parent", "--clearenv", "--cap-drop",
                         "--dev", "--tmpfs", "/profile/wine", "/probe/fixture/Gain.dll"} <= set(args))
        self.assertFalse({"--bind", "/etc", "/home", "--share-net", "bad-command"} & set(args))
        self.assertIn("-nolisten tcp", runner.BOOT)
        self.assertEqual(args[-2:], ["256", "10000"])
        self.assertEqual([x for x in args if str(temp) in x and x.endswith(".dll")],
                         [str(temp / "probe/Gain64.dll")])

    def test_timeout_is_fatal(self):
        root = self.work()
        with patch.object(runner.subprocess, "run", side_effect=subprocess.TimeoutExpired("synthetic", 1)) as stub:
            with self.assertRaises(subprocess.TimeoutExpired):
                runner.run_one(root, root, None, 1, 1, "isolated", 128, 128)
            self.assertEqual(stub.call_args.kwargs["timeout"], runner.TIMEOUT)
            self.assertEqual(stub.call_args.kwargs["stdin"], subprocess.DEVNULL)

    def test_observer_counts_each_host_once(self):
        root = self.work()
        for pid in (1, 2, 3):
            folder = root / str(pid)
            folder.mkdir()
            path = observer.MODULE if pid < 3 else "/probe/host"
            (folder / "maps").write_text(f"mapping {path}\n" * 7)
            (folder / "smaps_rollup").write_text(f"Rss: 3333 kB\nPss: {pid * 100} kB\n")
        self.assertEqual(observer.sample(root), {"hosts": 2, "pss_kib": 300, "inaccessible": 0})
        (root / "2/smaps_rollup").unlink()
        self.assertIsNone(observer.sample(root)["pss_kib"])

    def test_missing_measurements_are_not_zeroes(self):
        log = "LAB_WINDOW_BEGIN\nLAB_WINDOW_END\nLAB_OBSERVER "
        empty = runner.observations(log + "[]", "shared")
        self.assertFalse(empty["host_count_confirmed"])
        self.assertIsNone(empty["hosts_pss_peak_kib"])
        readings = [{"hosts": 4, "pss_kib": value, "inaccessible": 0} for value in (2048, 2010)]
        result = runner.observations(log + json.dumps(readings), "isolated")
        self.assertTrue(result["host_count_confirmed"])
        self.assertEqual(result["hosts_pss_peak_kib"], 2048)
        self.assertFalse(runner.observations(log + json.dumps(readings), "shared")["host_count_confirmed"])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--work", type=Path, required=True)
    WORK = parser.parse_args().work.resolve(strict=True)
    unittest.main(argv=[__file__], verbosity=2)
