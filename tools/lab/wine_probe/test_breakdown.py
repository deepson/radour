#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Synthetic /proc, child and audio fixtures. No external process, compiler or actual /proc access."""
import argparse
import importlib.util
import io
import json
from pathlib import Path
import struct
import tempfile
import unittest
from unittest.mock import Mock, patch


def module(name):
    spec = importlib.util.spec_from_file_location(name, Path(__file__).with_name(name + ".py"))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


report = module("breakdown_report")
probe = report.probe
observer = module("breakdown_observer")
fixture = module("test_runner")
WORK = None


def payload():
    out = bytearray(struct.pack("<QQ4f", 10000000, 30000, .5, 1, .5, 1))
    for bank in range(17):
        for c in (0, 1):
            for i in range(128):
                sample = ((73 * (i + c*128) + 59*bank + c*31) % 1023 - 511) / 512
                out.extend(struct.pack("<f", sample * .25))
    out.extend(struct.pack("<256Q", *([1] * 256)))
    out.extend(struct.pack("<8192Q", *([2] * 8183 + [5] * 9)))
    return bytes(out)


def task(proc, pid, tid, name, mapped, start=1, increment=0):
    root = proc / str(pid)
    folder = root / "task" / str(tid)
    folder.mkdir(parents=True, exist_ok=True)
    (root / "maps").write_text(f"00400000-00452000 r-xp 00000000 01:2e 80 {mapped}\n")
    row = ["S"] + ["0"] * 49
    row[11:13] = [str(10+increment), str(3+increment)]
    row[19] = str(start)
    (folder / "stat").write_text(f"{tid} ({name}) " + " ".join(row) + "\n")
    (folder / "schedstat").write_text(f"{100+increment} {20+increment} {3+increment}\n")


def fake_snapshot(root, mode):
    task(root, 119, 119, "hidden ) loader", "/probe/host")
    task(root, 119, 120, "adhoc-acceptor", "/probe/host")
    if mode != "native":
        task(root, 220, 220, "server", "/runtime/wine/bin/wineserver")
        task(root, 221, 221, "service", "/runtime/wine/lib/wine/x86_64-unix/ntdll.so")
        task(root, 222, 222, "display", "/xvfb")
    for n in range({"isolated": 4, "shared": 1}.get(mode, 0)):
        task(root, 300+n, 300+n, "bridge", "/runtime/yabridge/yabridge-host.exe.so")
        task(root, 300+n, 400+n, "audio-1", "/runtime/yabridge/yabridge-host.exe.so")
    return observer.snapshot(root, 119, mode)


def fake_run(root, mode):
    sample = fake_snapshot(root, mode)
    child = Mock(pid=119, stdout=io.BytesIO(b"LWD" + payload()), stdin=io.BytesIO())
    child.wait.return_value = 0
    with patch.object(observer, "snapshot", return_value=sample):
        content, info = observer.observe(child, mode, root)
    assert child.stdin.getvalue() == b"!!!"
    return content + json.dumps(info).encode()


class BreakdownTest(unittest.TestCase):
    def setUp(self):
        if WORK is None:
            self.skipTest("supply --work")
        temp = tempfile.TemporaryDirectory(dir=WORK, prefix="lab-breakdown-")
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)

    def test_pins_and_fixed_paths(self):
        self.assertEqual(probe.OBSERVER, probe.runner.sha(probe.HERE / "breakdown_observer.py"))
        self.assertEqual(probe.SOURCE, probe.runner.sha(probe.HERE / "breakdown_host.c"))
        self.assertEqual(observer.LENGTH, probe.LENGTH)
        for mode in probe.MODES:
            args = probe.sandbox(self.root, mode)
            self.assertTrue({"--clearenv", "--unshare-all", "--cap-drop", "--die-with-parent"} <= set(args))
            self.assertFalse({"--bind", "--share-net", "/home", "/etc"} & set(args))
            paths = [args[i+2] for i, flag in enumerate(args) if flag == "--ro-bind"]
            self.assertEqual("/probe/Direct.exe" in paths, mode == "direct")
            self.assertEqual("/runtime/yabridge" in paths, mode in probe.runner.HOSTING)
            self.assertEqual("/runtime/wine" in paths, mode != "native")
            self.assertEqual("/probe/fixture/Gain.dll" in paths, mode != "native")
        with self.assertRaises(ValueError):
            probe.sandbox(self.root, "custom")
        fake = self.root / "Direct.exe"
        fake.write_bytes(b"bad")
        with patch.object(probe.subprocess, "check_output") as run:
            with self.assertRaises(ValueError):
                probe.verify_pe(fake, {})
            run.assert_not_called()

    def test_signal_and_clock(self):
        data = probe.envelope(payload())
        report.audio(data)
        self.assertEqual(data["chain_ns"], {"p50": 200, "p99": 200, "p999": 500, "max": 500})
        for i in (0, 16, 44):
            changed = bytearray(payload())
            changed[i:i+8] = b"\xff" * 8
            with self.assertRaises(ValueError):
                probe.envelope(changed)
        with self.assertRaises(ValueError):
            probe.envelope(payload()[:-8])

    def test_role_classification_and_privacy(self):
        for mode in probe.MODES:
            sample = observer.public_snapshot(fake_snapshot(self.root / mode, mode))
            self.assertNotIn("hidden", json.dumps(sample))
            if mode != "native":
                for role in ("display", "wine_client", "wineserver"):
                    self.assertEqual(sample["processes"][role], 1)
            if mode == "isolated":
                self.assertIn(["bridge", "audio_hint", 0, 0, 0, 4], sample["policies"])
            if mode == "direct":
                self.assertEqual(sample["processes"]["direct"], 1)

    def test_deltas_tid_reuse_and_missing_counts(self):
        task(self.root, 50, 50, "loader", "/probe/host")
        task(self.root, 50, 51, "worker", "/probe/host")
        first = observer.snapshot(self.root, 50, "native")
        task(self.root, 50, 50, "loader", "/probe/host", increment=7)
        task(self.root, 50, 51, "worker", "/probe/host", start=2, increment=300)
        second = observer.snapshot(self.root, 50, "native")
        delta = observer.difference(first, second)
        self.assertEqual((delta["appeared"], delta["disappeared"]), (1, 1))
        self.assertEqual(delta["groups"], [["loader", "primary", 1, 7, 7, 1, 7, 7, 7]])
        (self.root / "50/task/50/schedstat").unlink()
        third = observer.snapshot(self.root, 50, "native")
        self.assertIn(["loader", "primary", 1, 0, 0, 0, 0, 0, 0], observer.difference(second, third)["groups"])

    def test_reject_bad_barrier_and_aggregates(self):
        child = Mock(stdout=io.BytesIO(b"D"))
        with self.assertRaises(ValueError):
            observer.observe(child, "native", self.root)
        obs = json.loads(fake_run(self.root, "shared")[probe.LENGTH:])
        probe.validate(obs, "shared")
        with self.assertRaises(ValueError):
            probe.validate(obs, "isolated")
        obs["work"]["appeared"] = 1
        with self.assertRaises(ValueError):
            probe.validate(obs, "shared")

    def test_change_attribution(self):
        blob = fake_run(self.root, "shared")
        info = json.loads(blob[probe.LENGTH:])
        for phase in info["phases"][:2]:
            phase["policies"].append(["loader", "other", 0, 0, 0, 4])
        info["warmup"]["groups"].append(["loader", "other", 4, 0, 0, 4, 0, 0, 0])
        info["work"]["disappeared"] = 4
        issues = probe.validate(info, "shared")
        self.assertIn("task_churn", issues)
        row = dict(probe.envelope(blob[:probe.LENGTH]), mode="shared", issues=issues, observation=info)
        body = report.markdown([row])
        self.assertIn("| Обработка | 4 | 0 | 0 | loader.other × 4 | — |", body)
        self.assertNotIn("| Прогрев |", body)
        info["phases"][2]["policies"].append(["loader", "primary", 0, 0, 0, 1])
        with self.assertRaisesRegex(ValueError, "duplicate task group"):
            probe.validate(info, "shared")

    def test_report_and_tamper(self):
        out = self.root / "out"
        studio = self.root / "studio"
        studio.mkdir()
        build = Mock()
        build.environment.return_value = {}

        def child(args, **kw):
            mode = args[-1]
            if mode in probe.runner.HOSTING:
                kw["stderr"].write(fixture.synthetic(mode).encode())
            return Mock(stdout=fake_run(self.root / mode, mode))

        with patch.object(probe.runner, "stage"), patch.object(probe.runner, "runtime", return_value=1808), \
                patch.object(probe.runner, "controls", return_value=(build, {"sha256":probe.PINNED})), \
                patch.object(probe, "compile_hosts"), patch.object(probe.subprocess, "run", side_effect=child), \
                patch.object(probe.subprocess, "check_output", return_value=b"LWD"+payload()):
            probe.run(studio, self.root / "xvfb", out, execute=True)
        rows = report.analyze(out)
        self.assertEqual([r["mode"] for r in rows], list(probe.MODES))
        self.assertIn("wineserver", report.markdown(rows))
        (out / "01-native.json").write_text("{}")
        with self.assertRaises(ValueError):
            report.analyze(out)

    def test_reverse_repeat_order_and_bounds(self):
        modes = list(probe.MODES)
        self.assertEqual(probe.sequence("all", 2), modes + modes[::-1])
        for n in (False, 0, 4):
            with self.assertRaises(ValueError):
                probe.sequence("all", n)


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--work", type=Path, required=True)
    WORK = cli.parse_args().work.resolve(strict=True)
    unittest.main(argv=[__file__], verbosity=2)
