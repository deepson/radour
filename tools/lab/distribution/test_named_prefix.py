#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Check the real preflight/installer boundary. No EXE or Wine is executable here."""
import json
import os
from pathlib import Path
import shutil
import stat
import subprocess
import unittest
from unittest.mock import patch

import compat_check
import installer
import test_launch_windows as fixture
from test_windows_vst import mock_prefix, pe, put


class Named(unittest.TestCase):
    def setUp(self):
        s = self.s = fixture.StudioTests()
        s.setUp()
        self.addCleanup(s.doCleanups)
        self.checker = s.lib / "dawlab-compat-check"
        shutil.copyfile(compat_check.__file__, self.checker)
        self.checker.chmod(0o700)
        self.base = s.data / "dawlab9/windows/named"
        self.exe = s.base / "Плагин 1.exe"
        put(self.exe, b"MZ fixture")
        self.name = "Диктор_2-左"
        self.target = self.base / self.name / "pfx"

    def check(self, name, target, code, **opts):
        s = self.s
        before = fixture.snapshot(s.base)
        report = compat_check.check(s.root, opts.pop("wine", None), target, s.env,
                                    prepare_named=name, installer=self.exe, **opts)
        self.assertEqual(report["code"], code, report)
        self.assertEqual(report["ok"], code == "prepare_named")
        self.assertFalse(report["ready"])
        self.assertEqual(fixture.snapshot(s.base), before)

    def test_names_and_no_writes(self):
        for name in (self.name, "ю" * 48, "--help", "-dub", "０"):
            with self.subTest(name=name):
                self.check(name, self.base / name / "pfx", "prepare_named")
        for bad in ("", "test.2", "..", "/", "a b", "a\tb", "x" * 49, "1:2", "a/b", "☆", "x²"):
            with self.subTest(name=bad):
                self.check(bad, self.target, "prefix_name")
        self.check(self.name, self.s.prefix, "named_path")
        self.check(self.name, None, "prepare_conflict")
        self.check(self.name, self.target, "prepare_conflict", prepare_default=True)
        self.check(self.name, self.target, "prepare_conflict", wine=self.s.base / "proton")
        self.check(self.name, self.target, "graphics", vkd3d=True)

    def test_bundled_vulkan_notice_without_wine(self):
        s = self.s
        for name in ("dxgi",):
            put(s.root / "runtime/dxvk/x64" / (name + ".dll"), pe())
        for name in compat_check.VKD3D:
            put(s.root / "runtime/vkd3d-proton/x64" / (name + ".dll"), pe())
        helper = s.lib / "dawlab-graphics-check"
        shutil.copyfile(Path(__file__).with_name("graphics_check.py"), helper)
        helper.chmod(0o755)
        args = [self.checker, "--prepare-named", self.name, "--prefix", self.target, "--vkd3d"]
        report = json.loads(subprocess.check_output(args, env=s.env))
        self.assertTrue(report["ok"])
        self.assertFalse(report["graphics"]["ok"])  # synthetic distribution has no Wine backend
        self.assertEqual(report["graphics"]["code"], "no_backend")
        self.assertIn("Vulkan", " ".join(report["warnings"]))
        self.assertFalse(self.target.parent.exists())
        helper.rename(s.lib / "disabled")
        helper.symlink_to(s.lib / "disabled")
        report = json.loads(subprocess.check_output(args, env=s.env))
        self.assertTrue(report["ok"])
        self.assertNotIn("graphics", report)
        self.assertIn("недоступна", " ".join(report["warnings"]))

    def test_reserved_names_and_links(self):
        self.target.parent.mkdir(parents=True)
        self.check(self.name, self.target, "named_exists")
        mock_prefix(self.target)
        self.check(self.name, self.target, "named_exists")
        (self.base / "link").symlink_to(self.target.parent)
        self.check("link", self.base / "link/pfx", "link")
        with patch("installer.managed_runtime", side_effect=AssertionError("unexpected Wine preparation")):
            for name in ("link", self.name, "wrong", "outside/dir"):
                with self.assertRaises(installer.ConfigurationError):
                    installer.plan(self.s.root, self.exe, None, self.target, self.s.env, prepare_named=name)

    def test_real_preflight_then_one_exclusive_reservation(self):
        s = self.s
        parent = dict(s.env, DAWLAB_WINDOWS_DATA_HOME=str(s.data), XDG_DATA_HOME=str(s.base / "wrong"))
        real_run = subprocess.run
        calls = []

        def invoke(cmd, **kwargs):
            if cmd[0] == str(self.checker):
                return real_run(cmd, **kwargs)
            self.assertEqual(cmd, [str(s.helper), "prepare", "--root", str(s.root), "--prefix", str(self.target)])
            calls.append(cmd)
            self.assertEqual(stat.S_IMODE(self.target.parent.stat().st_mode), 0o700)
            self.assertFalse(self.target.exists())
            mock_prefix(self.target)
            record = {"prefix": str(self.target), "wine": str(s.wine), "dlls": {}}
            return subprocess.CompletedProcess(cmd, 0, stdout=json.dumps(record))

        with patch("installer.subprocess.run", side_effect=invoke):
            args, env, cwd = installer.plan(s.root, self.exe, None, self.target, parent,
                                            prepare_named=self.name)
            self.assertEqual(args, [str(s.wine), str(self.exe)])
            self.assertEqual(cwd, self.exe.parent)
            self.assertEqual(env["WINEPREFIX"], str(self.target))
            self.assertEqual(env["WINEDEBUG"], "-all")
            self.assertEqual(env["XDG_DATA_HOME"], str(s.data))
            self.assertFalse((s.base / "wrong").exists())
            self.assertFalse(s.prefix.exists())
            with self.assertRaises(installer.ConfigurationError):
                installer.plan(s.root, self.exe, None, self.target, parent, prepare_named=self.name)
        self.assertEqual(len(calls), 1)

    def test_reservation_race_never_reuses_existing_prefix(self):
        s = self.s
        real_run = subprocess.run

        def race(cmd, **kwargs):
            self.assertEqual(cmd[0], str(self.checker))
            result = real_run(cmd, **kwargs)
            self.assertEqual(result.returncode, 0)
            mock_prefix(self.target)
            return result

        with patch("installer.subprocess.run", side_effect=race), self.assertRaises(FileExistsError):
            installer.plan(s.root, self.exe, None, self.target, s.env, prepare_named=self.name)
        with patch("installer.subprocess.run", side_effect=AssertionError("unexpected reuse")):
            with self.assertRaises(installer.ConfigurationError):
                installer.managed_runtime(s.root, s.wine, self.target, True, False, False, fresh=True)

    def test_failed_setup_keeps_reserved_directory(self):
        s = self.s
        with patch("installer.managed_runtime", side_effect=installer.ConfigurationError("failed")):
            with self.assertRaisesRegex(installer.ConfigurationError, "failed"):
                installer.plan(s.root, self.exe, None, self.target, s.env, prepare_named=self.name)
        self.assertTrue(self.target.parent.is_dir())
        self.check(self.name, self.target, "named_exists")


if __name__ == "__main__":
    unittest.main()
