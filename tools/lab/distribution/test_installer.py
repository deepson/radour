#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Inspect launch plans. No child process, Wine, prefix or executable is run."""
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch
import json
from installer import plan, ConfigurationError


class InstallPlan(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.folder = self.root / "dawlab9/windows/default/pfx"
        (self.folder / "drive_c").mkdir(parents=True)
        (self.folder / "system.reg").touch()
        self.wine = self.root / "runtime/wine/bin/wine"
        self.wine.parent.mkdir(parents=True)
        self.wine.touch(mode=0o700)
        self.exe = self.root / "Тест плагина $(ignored) ' и пробелы.EXE"
        self.exe.write_bytes(b"MZ test only")
        self.env = dict(HOME=str(self.root), XDG_DATA_HOME=str(self.root), WINEPREFIX="/wrong",
                        WINELOADER="/wrong", GTK_PATH="/wrong", ARDOUR_DLL_PATH="/wrong",
                        LD_PRELOAD="/wrong", DISPLAY=":54", STEAM_COMPAT_DATA_PATH="/wrong")

    def test_isolated_wine(self):
        before = self.env.copy()
        args, env, cwd = plan(self.root, self.exe, None, None, self.env)
        self.assertEqual(args, [str(self.wine), str(self.exe)])
        self.assertEqual(cwd, self.root)
        self.assertEqual(env["WINEPREFIX"], str(self.folder))
        self.assertEqual(env["DISPLAY"], ":54")
        self.assertNotIn("/wrong", env.values())
        self.assertEqual(before, self.env)

    def test_proton_without_prefix_migration(self):
        proton = self.root / "proton"
        proton.touch(mode=0o700)
        with self.assertRaises(ConfigurationError):
            plan(self.root, self.exe, proton, self.folder, self.env)
        (self.folder.parent / "version").touch()
        args, env, cwd = plan(self.root, self.exe, proton, self.folder, self.env)
        self.assertEqual(args, [str(proton), "run", str(self.exe)])
        self.assertEqual(env["STEAM_COMPAT_DATA_PATH"], str(self.folder.parent))
        self.assertNotIn("WINELOADER", env)

    @patch("installer.subprocess.run")
    def test_preflight_failure_stops_before_prepare(self, run):
        def reject(root, wine, prefix, environ, **kwargs):
            self.assertEqual((root, wine, prefix), (self.root, None, None))
            self.assertTrue(kwargs["prepare_default"])
            self.assertEqual(kwargs["installer"], self.exe)
            raise ValueError("incompatible")

        with self.assertRaisesRegex(ValueError, "incompatible"):
            plan(self.root, self.exe, None, None, self.env, prepare_default=True, preflight=reject)
        run.assert_not_called()

    @patch("installer.subprocess.run")
    def test_first_use_and_verified_overrides(self, run):
        helper = self.root / "lib/ardour9/dawlab-windows-vst"
        helper.parent.mkdir(parents=True)
        helper.touch(mode=0o700)
        self.folder.rename(self.folder.parent / "other")
        record = {"prefix": str(self.folder), "wine": str(self.wine), "dlls": {"dxgi": "hash", "d3d9": "hash"}}

        def mock_prepare(cmd, **kwargs):
            self.assertEqual(cmd, [str(helper), "prepare", "--root", str(self.root),
                                   "--prefix", str(self.folder), "--dxvk"])
            self.assertNotIn("WINEPREFIX", kwargs["env"])
            (self.folder.parent / "other").rename(self.folder)
            (self.folder / ".dawlab-wine.json").write_text(json.dumps(record))
            return type("Response", (), dict(returncode=0, stdout=json.dumps(record)))
        run.side_effect = mock_prepare
        _, env, _ = plan(self.root, self.exe, None, None, self.env, prepare_default=True, dxvk=True)
        self.assertEqual(env["WINEDLLOVERRIDES"], "d3d9,dxgi=n")
        run.side_effect = None
        run.return_value.returncode = 0
        run.return_value.stdout = json.dumps({"checks": {"prefix": {"value": record}}})
        plan(self.root, self.exe, None, None, self.env, prepare_default=True, vkd3d=True)
        self.assertEqual(run.call_args.args[0][1], "status")
        self.assertNotIn("--vkd3d", run.call_args.args[0])
        run.return_value.returncode = 1
        with self.assertRaises(ConfigurationError):
            plan(self.root, self.exe, None, None, self.env, prepare_default=True)

    @patch("installer.subprocess.run")
    def test_never_prepare_an_existing_or_explicit_directory(self, run):
        for target in (None, self.root / "missing"):
            with self.assertRaises(ConfigurationError):
                plan(self.root, self.exe, None, target, self.env, prepare_default=True)
        run.assert_not_called()

    def test_refusals(self):
        for exe, wine, pfx in [("setup.exe", None, None), (self.wine, None, None),
                               (self.exe, "wine", None), (self.exe, self.root, None),
                               (self.exe, None, self.root / "missing")]:
            with self.assertRaises(ConfigurationError):
                plan(self.root, exe, wine, pfx, self.env)
        self.exe.write_bytes(b"not an executable")
        with self.assertRaises(ConfigurationError):
            plan(self.root, self.exe, None, None, self.env)
        self.assertFalse((self.root / "missing").exists())


if __name__ == "__main__":
    unittest.main()
