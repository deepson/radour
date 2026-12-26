#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Offline preflight against synthetic trees. Every process boundary is mocked."""
import argparse
from contextlib import redirect_stdout
import io
import json
import os
from pathlib import Path
import subprocess
import unittest
from unittest.mock import patch

import compat_check as compat
import launch_windows
import test_launch_windows as fixture
from test_windows_vst import mock_prefix, pe, put
import windows_vst as vst


class Preflight(unittest.TestCase):
    def setUp(self):
        for module, name in ((subprocess, "Popen"), (os, "execve")):
            self.enterContext(patch.object(module, name, side_effect=AssertionError("unexpected process")))
        s = self.s = fixture.StudioTests()
        self.addCleanup(s.doCleanups)
        s.setUp()
        self.exe = s.base / "Установка (тест).EXE"
        put(self.exe, b"MZ test")
        self.before_env = dict(s.env)

    def check(self, code="ready", *, default=False, **kwargs):
        s = self.s
        before = fixture.snapshot(s.base)
        # No discovery and no writes, even for the first-use path.
        with patch.object(os, "scandir", side_effect=AssertionError("unexpected scan")), \
                patch.object(os, "mkdir", side_effect=AssertionError("unexpected creation")):
            result = compat.check(s.root, s.wine, None if default else s.prefix,
                                  s.env, installer=self.exe, **kwargs)
        self.assertEqual(fixture.snapshot(s.base), before)
        self.assertEqual(result["code"], code, result)
        self.assertIs(result["ok"], code in ("ready", "prepare_default"))
        self.assertIs(result["ready"], code == "ready")
        self.assertTrue(result["dry_run"])
        self.assertNotIn("do-not-echo", json.dumps(result))
        return result

    def proton(self):
        self.s.prefix = self.s.base / "compatdata/1/pfx"
        self.s.wine = self.s.base / "Proton Test/proton"
        self.s.revision()
        return self.s.wine.parent / "files"

    def external(self):
        s = self.s
        s.wine = s.base / "Wine Custom/bin/wine"
        put(s.wine.with_name("wine64"), s.elf, True)
        s.wine.symlink_to("wine64")
        put(s.wine.with_name("wineserver"), s.elf, True)
        s.prefix = s.base / "Voice A"
        s.revision()

    def compare_plans(self, result):
        s = self.s
        proton = s.wine.name == "proton"
        args = argparse.Namespace(root=s.root, wine=None if proton else s.wine,
                                  proton=s.wine if proton else None, loader=None, command="status",
                                  prefix=s.prefix, profile=s.folder, dxvk=False, vkd3d=False)
        status = vst.status(args)
        self.assertTrue(status["static_ok"], status)
        self.assertEqual(status["checks"]["wine"]["value"], [result["loader"], result["server"]])
        raw = json.dumps(status)
        with patch.object(subprocess, "run", return_value=subprocess.CompletedProcess(
                [], 0, stdout=raw.encode())) as run, patch.object(launch_windows, "__file__", str(s.tool)):
            args.wine = s.wine
            args.launch = False
            args.confirm_sha256 = None
            dry = launch_windows.execute(args, s.env)
            self.assertEqual(run.call_args.args[0][:2], [s.helper, "status"])
        for name, value in result["vst"]["environment"].items():
            if name == "WINEDEBUG" and "WINEDEBUG" not in dry["environment"]:
                self.assertNotIn("DAWLAB_WINDOWS_DATA_HOME", dry["environment"])  # older lane
                continue
            self.assertEqual(dry["environment"][name], value)
        if Path(__file__).with_name("installer.py").is_file():
            import installer
            with patch.object(subprocess, "run", return_value=subprocess.CompletedProcess(
                    [], 0, stdout=raw)) as run:
                command, env, cwd = installer.plan(s.root, self.exe, s.wine, s.prefix, s.env)
            self.assertEqual(run.call_count, int(result["managed"]))
            self.assertEqual(command, [str(s.wine)] + (["run"] if proton else []) + [str(self.exe)])
            self.assertEqual(cwd, self.exe.parent)
            self.assertEqual(result["installer"]["environment"],
                             {k: v for k, v in env.items() if k.startswith(("WINE", "STEAM_COMPAT_"))})
        self.assertEqual(s.env, self.before_env)

    def test_external_wine_keeps_selected_link_and_resolves_host(self):
        self.external()
        result = self.check()
        self.assertIsNone(result["script"])
        self.assertEqual(result["installer"]["environment"]["WINELOADER"], str(self.s.wine))
        self.assertEqual(result["loader"], str(self.s.wine.resolve()))
        self.assertTrue(result["vst"]["ok"])
        self.compare_plans(result)

    def test_external_proton_script_only_for_installer(self):
        bundle = self.proton()
        result = self.check()
        self.assertEqual(result["mode"], "proton")
        self.assertEqual(result["script"], str(self.s.wine))
        self.assertEqual(result["loader"], str(bundle / "bin/wine64"))
        self.assertEqual(result["installer"]["verb"], "run")
        self.assertNotIn("WINELOADER", result["installer"]["environment"])
        self.assertNotIn("STEAM_COMPAT_DATA_PATH", result["vst"]["environment"])
        self.compare_plans(result)

    def test_existing_managed_wine_and_hashes(self):
        s = self.s
        s.revision(dxvk=True)
        result = self.check(default=True, prepare_default=True, vkd3d=True)
        self.assertTrue(result["warnings"])
        self.assertEqual(result["installer"]["environment"]["WINEDLLOVERRIDES"], "dxgi=n")
        self.compare_plans(result)
        dll = s.prefix / "drive_c/windows/system32/dxgi.dll"
        dll.write_bytes(b"changed")
        self.check("dll_changed")
        marker = s.prefix / vst.MARKER
        marker.write_text('{"wine":"first","wine":"second"}')
        self.check("marker")
        marker.write_text(json.dumps({"wine": "/other", "prefix": str(s.prefix), "dlls": {}}))
        self.check("wine_mismatch")

    def test_first_use_only_previews_and_matches_preparer(self):
        s = self.s
        self.check("prefix_missing", default=True)
        self.check("prepare_conflict", prepare_default=True)
        self.check("prepare_default", default=True, prepare_default=True)
        self.check("graphics", default=True, prepare_default=True, vkd3d=True)
        for group, names in (("dxvk", ("dxgi",)), ("vkd3d-proton", vst.VKD3D)):
            for name in names:
                put(s.root / "runtime" / group / "x64" / (name + ".dll"), pe())
        plan = self.check("prepare_default", default=True, prepare_default=True, vkd3d=True)
        with redirect_stdout(io.StringIO()) as out:
            self.assertEqual(vst.main(["prepare", "--dry-run", "--root", str(s.root),
                                       "--prefix", str(s.prefix), "--vkd3d"]), 0)
        expected = json.loads(out.getvalue())["environment"]
        self.assertEqual(plan["installer"]["environment"], {**expected, "WINEDEBUG": "-all"})
        self.assertFalse(s.prefix.exists())
        (s.root / "runtime/dxvk/x64/dxgi.dll").write_bytes(pe(b"\x4c\x01"))
        self.check("graphics", default=True, prepare_default=True, vkd3d=True)

    def test_xdg_from_active_revision_and_cli_is_json(self):
        s = self.s
        s.revision()
        s.env.update(DAWLAB_WINDOWS_DATA_HOME=str(s.data), XDG_DATA_HOME=str(s.folder / "data"))
        original = dict(s.env)
        self.assertEqual(self.check(default=True)["prefix"], str(s.prefix))
        self.assertEqual(s.env, original)
        with patch.dict(os.environ, s.env, clear=True), redirect_stdout(io.StringIO()) as out:
            self.assertEqual(compat.main(["--root", str(s.root), "--exe", str(self.exe)]), 0)
        self.assertEqual(json.loads(out.getvalue())["mode"], "wine")
        with redirect_stdout(io.StringIO()) as out:
            self.assertEqual(compat.main(["--run"]), 1)
        self.assertEqual(json.loads(out.getvalue())["code"], "arguments")

    def test_proton_old_layout_or_missing_distribution(self):
        bundle = self.proton()
        (bundle / "bin/wine64").rename(bundle / "bin/wine")
        bundle.rename(bundle.with_name("dist"))
        self.assertTrue(self.check()["loader"].endswith("/dist/bin/wine"))
        bundle.mkdir()
        self.check("proton_layout")

    def test_proton_bad_components_block_before_installation(self):
        bundle = self.proton()
        s = self.s
        self.check("proton_prefix", default=True)
        self.check("prepare_conflict", default=True, prepare_default=True)
        for path, code in ((s.wine, "proton_script"), (s.prefix.parent / "version", "proton_version"),
                           (bundle / "bin/wine64", "wine"), (bundle / "bin/wineserver", "server"),
                           (bundle / "lib64/wine/x86_64-unix/ntdll.so", "proton_layout")):
            with self.subTest(path=path):
                data = path.read_bytes()
                path.write_bytes(b"")
                self.check(code)
                path.write_bytes(data)
        outside = s.base / "other/wine64"
        put(outside, s.elf, True)
        (bundle / "bin/wine64").rename(bundle / "old")
        (bundle / "bin/wine64").symlink_to(outside)
        self.check("proton_layout")
        s.wine = s.root / "runtime/wine/bin/wine"
        self.check("proton_prefix")

    def test_prefix_constraints_no_unrequested_preparation(self):
        s = self.s
        mock_prefix(s.prefix)
        self.check("foreign_prefix", default=True, prepare_default=True)
        (s.prefix / ".dawlab").mkdir()
        self.check("incomplete")
        (s.prefix / ".dawlab").rename(s.base / "old")
        (s.prefix / "system.reg").write_bytes(b"#arch=win32\n")
        self.check("prefix_arch")
        (s.prefix / "system.reg").write_bytes(b"#arch=win64\n")
        (s.prefix / "dosdevices/c:").symlink_to(s.base)
        self.check("drive_c")
        (s.prefix / "dosdevices").rename(s.base / "missing")
        self.check("prefix_layout")
        s.prefix.rename(s.base / "moved")
        s.prefix.symlink_to(s.base / "moved")
        self.check("link")

    def test_no_search_or_script_fallback(self):
        s = self.s
        mock_prefix(s.prefix)
        s.wine.with_name("wineserver").rename(s.base / "elsewhere")
        self.check("server")
        s.wine.write_bytes(b"#!/bin/sh\nexit 0")
        self.check("wine")
        with self.assertRaises(compat.CompatibilityError) as failed:
            compat.require_compatible(s.root, "wine", s.prefix, s.env)
        self.assertEqual(failed.exception.code, "path")

    def test_bridge_matters_for_managed_status(self):
        s = self.s
        s.revision(dxvk=True)
        s.bridge.rename(s.base / "other")
        self.check("bridge")
        (s.prefix / vst.MARKER).rename(s.base / "saved")
        result = self.check()
        self.assertFalse(result["vst"]["ok"])
        self.assertTrue(result["warnings"])

    def test_split_layout_valid_for_managed_status_but_not_launcher(self):
        s = self.s
        s.revision(dxvk=True)
        for directory in ("lib", "bin"):
            (s.bridge / directory).mkdir()
        for path in s.bridge.iterdir():
            if path.is_file():
                path.rename(s.bridge / ("lib" if path.name.startswith("lib") else "bin") / path.name)
        self.assertEqual(self.check()["vst"]["code"], "bridge_layout")
        self.assertEqual(vst.bridge_files(s.root)[1], s.bridge / "lib")
        s.helper.rename(s.base / "removed")
        self.check("helper")

    def test_unrelated_executable_and_missing_helper(self):
        s = self.s
        mock_prefix(s.prefix)
        s.helper.rename(s.base / "removed")
        self.assertFalse(self.check()["vst"]["ok"])
        for name in ("wineboot", "wineserver", "wine64-preloader", "editor"):
            s.wine = s.wine.with_name(name)
            if not s.wine.exists():
                put(s.wine, s.elf, True)
            self.check("wine")

    def test_invalid_installer_and_permissions(self):
        s = self.s
        mock_prefix(s.prefix)
        self.exe.write_bytes(b"bad")
        self.check("installer")
        self.exe.write_bytes(b"MZ")
        s.prefix.chmod(0o500)
        self.check("not_writable")


if __name__ == "__main__":
    unittest.main()
