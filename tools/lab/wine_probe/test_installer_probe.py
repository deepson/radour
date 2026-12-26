#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Synthetic installer checks. Only --compile invokes MinGW. No Windows program runs."""
import argparse
import contextlib
import hashlib
import importlib.util
import io
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location("probe", Path(__file__).with_name("installer_probe.py"))
probe = importlib.util.module_from_spec(spec)
spec.loader.exec_module(probe)
WORK = None
COMPILE = False


class TestInstaller(unittest.TestCase):
    def work(self):
        folder = tempfile.TemporaryDirectory(dir=WORK, prefix="Тест установки ")
        self.addCleanup(folder.cleanup)
        return Path(folder.name)

    def test_pinned_helper(self):
        helper = probe.HERE.parent / "distribution/installer.py"
        self.assertEqual(probe.HELPER_SHA, probe.runner.sha(helper))
        for name, digest in probe.NAMED.items():
            source = name.removeprefix("dawlab-").replace("-", "_") + ".py"
            self.assertEqual(digest, probe.runner.sha(helper.with_name(source)))
        root = self.work()
        changed = root / "changed"
        changed.write_bytes(helper.read_bytes() + b"\n")
        with self.assertRaisesRegex(ValueError, "unverified"):
            probe.runner.stage(changed, root / "stage", probe.HELPER_SHA)

    def test_no_program_or_passthrough_options(self):
        base = ["--studio", "S", "--out", "O", "--xvfb", "X"]
        self.assertFalse(probe.options(base).execute)
        for option in ("--exe", "--wine", "--prefix", "--argv", "--"):
            with self.subTest(option=option), contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
                probe.options(base + [option, "another.exe"])
        for option in ("--exec", "--prepare-default"):
            with self.subTest(option=option), contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
                probe.options(base + [option])

    def test_private_mounts(self):
        temp = self.work()
        cmd = probe.sandbox(temp)
        self.assertEqual(cmd[0], "/usr/bin/bwrap")
        self.assertTrue({"--unshare-all", "--die-with-parent", "--new-session", "--cap-drop",
                         "ALL", "--clearenv", "--dev", "--tmpfs", "/profile"} <= set(cmd))
        self.assertFalse({"--bind", "--share-net", "/home", "/etc", "/runtime/yabridge"} & set(cmd))
        mounts = {cmd[i + 2]: cmd[i + 1] for i, flag in enumerate(cmd) if flag == "--ro-bind"}
        staged = {dst: src for dst, src in mounts.items() if src.startswith(str(temp))}
        self.assertEqual(staged, {dst: str(temp / src) for src, dst in [
            ("passwd", "/etc/passwd"), ("group", "/etc/group"), ("Xvfb", "/xvfb"),
            ("runtime/wine", "/studio/runtime/wine"), ("installer", "/studio/" + probe.HELPER),
            ("probe.exe", probe.EXE), ("driver.py", "/probe/driver.py")]})
        env = {cmd[i + 1]: cmd[i + 2] for i, flag in enumerate(cmd) if flag == "--setenv"}
        self.assertEqual((env["DISPLAY"], env["WINEPREFIX"], env["LC_ALL"]), (":3", probe.PREFIX, "C.UTF-8"))
        self.assertIn("-nolisten tcp", cmd[-2])
        self.assertIn('test ! -e "$WINEPREFIX"', cmd[-2])
        self.assertNotIn(str(temp), cmd[-2])

    def test_checked_installer_adds_only_diagnostics(self):
        temp = self.work()
        cmd = probe.sandbox(temp, checked=True)
        index = cmd.index("/studio/lib/ardour9/dawlab-compat-check")
        self.assertEqual(cmd[index-2:index], ["--ro-bind", str(temp / "dawlab-compat-check")])
        self.assertEqual(cmd[:index-2] + cmd[index+1:], probe.sandbox(temp))

    def test_named_probe_keeps_only_fixed_helpers(self):
        cmd = probe.sandbox(self.work(), named=True)
        self.assertFalse({"--bind", "--share-net", "/home", "/etc"} & set(cmd))
        self.assertIn("/studio/runtime/yabridge", cmd)
        for helper in probe.NAMED:
            self.assertIn("/studio/lib/ardour9/" + helper, cmd)
        rows = self.exercise()
        with self.assertRaises(ValueError):
            probe.verify(json.dumps(rows), True)
        digest = hashlib.sha256(probe.PAYLOAD).hexdigest()
        rows += [["named", 0, digest], ["reserved", 2, digest], ["existing", 0, digest]]
        self.assertEqual(probe.verify(json.dumps(rows), True), rows)
        rows[-2][1] = 0
        with self.assertRaises(ValueError):
            probe.verify(json.dumps(rows), True)

    def test_refuse_existing_output_or_studio(self):
        root = self.work()
        (root / "Studio").mkdir()
        for out in (root, root / "Studio/subdir"):
            with self.assertRaises((ValueError, FileExistsError)):
                probe.probe(root / "Studio", root / "absent", out)
        self.assertFalse((root / "Studio/subdir").exists())

    def test_explicit_execution_and_timeout(self):
        root = self.work()
        studio = root / "Studio"
        helper = studio / probe.HELPER
        helper.parent.mkdir(parents=True)
        helper.touch(mode=0o755)
        helper.chmod(0o755)

        def fake_build(temp):
            (temp / "probe.c").write_text(probe.SOURCE)

        inventory = studio / "share/dawlab/runtime.json"
        inventory.parent.mkdir(parents=True)
        inventory.write_bytes(b"synthetic inventory")
        with patch.object(probe.runner, "stage"), patch.object(probe.studio_runtime, "runtime", return_value=1808), \
                patch.object(probe.studio_runtime, "packages", return_value=probe.runner.PACKAGES), \
                patch.object(probe, "compile_fixture", side_effect=fake_build), \
                patch.object(subprocess, "run", side_effect=subprocess.TimeoutExpired("synthetic", 1)) as stub:
            report = probe.probe(studio, root / "Xvfb", root / "dry")
            stub.assert_not_called()
            self.assertFalse(report["executed"])
            self.assertEqual(report["cases"], [])
            with self.assertRaises(subprocess.TimeoutExpired):
                probe.probe(studio, root / "Xvfb", root / "failed", execute=True)
            self.assertEqual(stub.call_count, 1)
            self.assertEqual(stub.call_args.args[0][0], "/usr/bin/bwrap")
            self.assertFalse((root / "failed/report.json").exists())

    def exercise(self, fault=""):
        # Execute the exact driver logic against a temporary tree. Both process
        # entry points are replaced before loading the private script.
        root = self.work()
        prefix = root / Path(probe.PREFIX).name
        drive = prefix / "drive_c"
        drive.mkdir(parents=True)
        (prefix / "dosdevices").mkdir()
        (prefix / "dosdevices/c:").symlink_to(".." if fault == "mapping" else "../drive_c")
        marker = drive / probe.MARKER
        calls = iter([("missing", 2, b"I"), ("cancel", 199, b"C"), ("error", 37, b"E"),
                      ("created", 0, b"I"), ("repeat", 0, b"I")])
        env = {"WINEPREFIX": str(prefix), "WINESERVER": "/synthetic/server"}

        def fake(cmd, **kwargs):
            if cmd == [env["WINESERVER"], "-w"]:
                self.assertIsNone(next(calls, None))
                return subprocess.CompletedProcess(cmd, 0)
            phase, code, action = next(calls)
            target = root / "Нет префикса" if phase == "missing" else prefix
            self.assertEqual(cmd, ["/studio/lib/ardour9/dawlab-installer", "--exe", probe.EXE,
                                   "--prefix", str(target)])
            self.assertEqual(kwargs["input"], action)
            self.assertNotEqual(kwargs["env"]["WINEPREFIX"], str(target))
            self.assertNotIn("shell", kwargs)
            if fault == "bait":
                Path(kwargs["env"]["WINEPREFIX"]).mkdir()
            if phase == "created" or (phase == "cancel" and fault == "early"):
                marker.write_bytes(probe.PAYLOAD)
            if phase == "repeat" and fault == "rewrite":
                os.utime(marker, (1, 1))
            if phase == "missing":
                return subprocess.CompletedProcess(cmd, code, b"", "Сначала подготовьте префикс".encode())
            return subprocess.CompletedProcess(cmd, code, (phase + "\n").encode(), b"")

        namespace = {"__name__": "synthetic"}
        with patch.object(subprocess, "Popen", side_effect=AssertionError("unexpected process")), \
                patch.object(subprocess, "run", side_effect=fake), contextlib.redirect_stderr(io.StringIO()):
            exec(compile(probe.driver_source(), "driver.py", "exec"), namespace)
            namespace["PREFIX"] = str(prefix)
            return namespace["exercise"](env)

    def test_exact_statuses_and_markers(self):
        rows = self.exercise()
        self.assertEqual(probe.verify(json.dumps(rows)), rows)
        self.assertEqual(rows[-1][2], hashlib.sha256(probe.PAYLOAD).hexdigest())
        for index in range(len(rows)):
            bad = [row.copy() for row in rows]
            bad[index][1] += 1
            with self.assertRaises(ValueError):
                probe.verify(json.dumps(bad))
        for bad in (rows[:-1], rows + rows, rows[::-1], rows[:3] + [["created", 0, None], rows[-1]]):
            with self.assertRaises(ValueError):
                probe.verify(json.dumps(bad))

    def test_reject_wrong_drive_prefix_and_writes(self):
        for fault in ("mapping", "bait", "early", "rewrite"):
            with self.subTest(fault=fault), self.assertRaises(ValueError):
                self.exercise(fault)

    def test_fixture(self):
        if not COMPILE:
            self.skipTest("supply --compile to build the fixed console PE")
        temp = self.work()
        probe.compile_fixture(temp)
        image = (temp / "probe.exe").read_bytes()
        self.assertEqual(image[:2], b"MZ")
        pe_offset = int.from_bytes(image[60:64], "little")
        self.assertEqual(image[pe_offset:pe_offset + 6], b"PE\0\0\x64\x86")
        self.assertIn(probe.EXE.encode("utf-16le"), image)
        self.assertIn(("C:\\" + probe.MARKER).encode("utf-16le"), image)
        self.assertIn(probe.PAYLOAD, image)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--work", type=Path, required=True)
    parser.add_argument("--compile", action="store_true")
    args = parser.parse_args()
    WORK = args.work.resolve(strict=True)
    COMPILE = args.compile
    unittest.main(argv=[__file__], verbosity=2)
