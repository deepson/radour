#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Build controls in an explicitly supplied workspace. Only the native fixture runs."""
import argparse
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest


def sibling(name):
    spec = importlib.util.spec_from_file_location(name, Path(__file__).with_name(name + ".py"))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


build = sibling("build")
plan = sibling("plan")
WORK = None


class Tests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        if WORK is None:
            raise unittest.SkipTest("use --work to specify a private scratch directory")
        area = tempfile.TemporaryDirectory(dir=WORK, prefix="probe-")
        cls.addClassCleanup(area.cleanup)
        cls.root = Path(area.name)
        cls.probe = cls.root / "control"
        cls.case = (48000, 128, 4, 20)
        cls.index = build.build(cls.probe, [cls.case, (44100, 131, 1, 23), (96000, 32, 16, 100)])
        cls.report = json.loads((cls.probe / "native-0.json").read_bytes())

    def test_pe_only(self):
        for width in (64, 32):
            path = self.probe / f"Gain{width}.dll"
            item = build.inspect_dll(path, width)
            self.assertFalse(item["windows_executed"])
            self.assertEqual(item["exports"], ["VSTPluginMain"])
            self.assertEqual(item["imports"], [])
            with self.assertRaises(ValueError):
                build.inspect_dll(path, 96 - width)
            corrupt = self.root / f"broken{width}.dll"
            corrupt.write_bytes(path.read_bytes().replace(b"VSTPluginMain", b"BADPluginMain"))
            with self.assertRaises(ValueError):
                build.inspect_dll(corrupt, width)

    def test_native_state_and_pcm_repeat(self):
        again = build.build(self.root / "repeat", [self.case])
        self.assertEqual(again["dlls"], self.index["dlls"])
        self.assertEqual(again["runs"][0]["pcm_sha256"], self.report["pcm_sha256"])
        self.assertEqual(len({item["pcm_sha256"] for item in self.index["runs"]}), 3)
        self.assertEqual(self.report["scheduler_before"].keys(),
                         {"policy", "raw_policy", "priority", "allowed_cpus", "nice"})
        self.assertEqual(self.report["scheduler_after"].keys(), self.report["scheduler_before"].keys())
        self.assertIsNone(self.report["xruns"])
        self.assertFalse(self.index["wine_executed"])

    def test_deadline_fractional_budget(self):
        low = 128 * 10**9 // 48000
        high = low + 1
        report = dict(self.report, finish_ns=[[low, 19], [high, 1]], deadline_misses=1,
                      finish={"p50": low, "p95": low, "p99": high, "p999": high, "max": high})
        build.verify(report, self.case)
        for changes in ({"deadline_misses": 0}, {"pcm_sha256": "0"*64},
                        {"restored_sha256": "1"*64}, {"finish_ns": [[low, 19]]}, {"xruns": 0}):
            with self.assertRaises(ValueError):
                build.verify(dict(report, **changes), self.case)

    def test_dry_sandbox_pair(self):
        runtime = self.root / "runtime-test"
        files = {}
        for name in sorted(plan.REQUIRED):
            item = runtime / name
            item.parent.mkdir(parents=True, exist_ok=True)
            item.write_bytes(b"synthetic data only")
            item.chmod(0o644)
            files[name] = dict(size=item.stat().st_size, mode=0o644, sha256=plan.digest(item))
        meta = runtime / "share/dawlab/runtime.json"
        meta.parent.mkdir(parents=True)
        meta.write_text(json.dumps({"schema": 1, "platform": "linux-x86_64", "files": files,
                                    "components": {key: {"version": "fixture"} for key in plan.ARCHIVES}}))
        meta.with_suffix(".json.sha256").write_text(plan.digest(meta) + "  runtime.json\n")
        bundle = plan.plan(self.probe, runtime, self.root / "plans", 0)
        self.assertTrue(bundle["dry_run"])
        self.assertFalse(bundle["execution_verified"])
        self.assertEqual(set(bundle["plans"]), {"isolated", "shared"})
        self.assertNotIn("group", (self.root / "plans/isolated.toml").read_text())
        self.assertIn('group = "lab-gain-probe"', (self.root / "plans/shared.toml").read_text())
        a, b = [item["argv"] for item in bundle["plans"].values()]
        self.assertEqual([x for x, y in zip(a, b) if x != y], [str(self.root / "plans/isolated.toml")])
        self.assertTrue({"--unshare-all", "--clearenv", "--dev", "--tmpfs", "/profile/wine"} <= set(a))
        self.assertNotIn("--bind", a)
        (runtime / "runtime/wine/bin/wine").write_bytes(b"modified")
        with self.assertRaises(ValueError):
            plan.plan(self.probe, runtime, self.root / "bad", 0)

    def test_existing_directory_untouched(self):
        with self.assertRaises(FileExistsError):
            build.build(self.probe, [self.case])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--work", type=Path, required=True)
    WORK = parser.parse_args().work.resolve(strict=True)
    unittest.main(argv=[__file__], verbosity=2)
