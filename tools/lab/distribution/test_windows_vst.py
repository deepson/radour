#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Offline tests. Never execute Wine, a host or any Windows code."""
import contextlib
import io
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import tomllib
import unittest
from unittest.mock import patch

import windows_vst as helper


def put(path, data, executable=False):
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("xb") as stream:
        stream.write(data)
    if executable:
        path.chmod(0o700)


def pe(machine=b"\x64\x86"):
    dos = b"MZ" + bytes(58) + (64).to_bytes(4, "little")
    return dos + b"PE\0\0" + machine + bytes(16) + b"\x00\x20\x0b\x02"


def mock_prefix(path):
    (path / "drive_c/windows/system32").mkdir(parents=True, exist_ok=True)
    (path / "dosdevices").mkdir()
    put(path / "system.reg", b"WINE REGISTRY Version 2\n#arch=win64\n")


def snapshot(root):
    return {str(p.relative_to(root)): p.read_bytes() if p.is_file() else None
            for p in root.rglob("*")}


class Profiles(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.base = Path(temp.name).resolve()
        self.root = self.base / 'Studio "Linux"'
        self.runtime = self.root / "runtime"
        self.bridge = self.runtime / "yabridge"
        self.prefix = self.base / "Synth A"
        self.plugins = self.prefix / "drive_c/Program Files/Effects"
        self.wine = self.runtime / "wine/bin/wine"
        self.profile = self.base / "Profile"
        # A local ELF fixture for structure checks. Never used to run Wine.
        self.elf = Path("/usr/bin/true").read_bytes()
        for path in (self.wine, self.wine.with_name("wineserver")):
            put(path, self.elf, True)
        self.home = self.base / "Unrelated"
        put(self.home / ".config/yabridgectl/config.toml", b"do not change\n")
        self.before = snapshot(self.home)
        env = patch.dict(os.environ, HOME=str(self.home), WINEPREFIX=str(self.home),
                         XDG_CONFIG_HOME=str(self.home / ".config"), WINELOADER="/wrong",
                         WINESERVER="/wrong", WINEDLLOVERRIDES="foo=n", DISPLAY=":77")
        env.start()
        self.addCleanup(env.stop)
        # No subprocess may run by default, even on an accidental test path.
        self.guard = patch.object(helper, "run", side_effect=AssertionError("unexpected process"))
        self.runner = self.guard.start()
        self.addCleanup(self.guard.stop)

    def tearDown(self):
        self.assertEqual(self.before, snapshot(self.home))

    def bridge_stub(self):
        for name in (*helper.LIBS, "yabridge-host.exe.so", "yabridgectl"):
            put(self.bridge / name, self.elf, True)
        put(self.bridge / "yabridge-host.exe", b'#!/bin/sh\nexec "$WINELOADER"\n', True)

    def graphics(self):
        for directory, names in (("dxvk", helper.DXVK), ("vkd3d-proton", helper.VKD3D)):
            for name in names:
                put(self.runtime / directory / "x64" / (name + ".dll"), pe() + name.encode())
        put(self.runtime / "dxvk/x64/extra.dll", pe())
        put(self.runtime / "dxvk/x32/dxgi.dll", pe(b"\x4c\x01"))

    def invoke(self, action, *options, success=True):
        args = [action, "--root", self.root]
        if action != "status":
            args += ["--prefix", self.prefix]
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            code = helper.main([str(a) for a in (*args, *options)])
        self.assertEqual(code, 0 if success else 1, (out.getvalue(), err.getvalue()))
        if out.getvalue():
            return json.loads(out.getvalue())
        self.assertTrue(err.getvalue())
        return err.getvalue()

    def boot(self, command, env, cwd):
        self.assertEqual(env["WINEPREFIX"], str(self.prefix))
        self.assertNotIn("DISPLAY", env)
        self.assertTrue(Path(env["HOME"]).is_relative_to(self.prefix))
        self.assertEqual(env["WINEARCH"], "win64")
        self.assertNotIn("foo", env["WINEDLLOVERRIDES"])
        if command[1:] == ["wineboot.exe", "-i"]:
            mock_prefix(self.prefix)
        else:
            self.assertEqual(command[1:], ["-w"])
        return ""

    def test_inventory_runs_nothing_and_reports_missing_components(self):
        before = snapshot(self.base)
        self.assertFalse(self.invoke("status", success=False)["static_ok"])
        self.assertEqual(snapshot(self.base), before)
        self.bridge_stub()
        status = self.invoke("status")
        self.assertTrue(status["static_ok"])
        self.assertFalse(status["checks"]["dxvk"]["ok"])
        self.assertFalse(self.invoke("status", "--dxvk", success=False)["static_ok"])
        self.assertFalse(self.prefix.exists())
        self.runner.assert_not_called()

    def test_fresh_prefix_and_custom_loader(self):
        self.runner.side_effect = self.boot
        loader = self.base / "selected/bin/wine"
        put(loader, self.elf, True)
        put(loader.with_name("wineserver"), self.elf, True)
        report = self.invoke("prepare", "--wine", loader)
        self.assertEqual(report["environment"]["WINELOADER"], str(loader))
        self.assertNotIn("WINEDLLOVERRIDES", report["environment"])
        self.assertEqual(self.runner.call_args_list[0].args[0][0], loader)
        self.assertEqual(self.runner.call_args_list[1].args[0][0], loader.with_name("wineserver"))
        self.bridge_stub()
        self.invoke("status", "--prefix", self.prefix, success=False)
        self.invoke("status", "--prefix", self.prefix, "--wine", loader)

    def test_only_known_x64_graphics_and_no_repeat(self):
        self.graphics()
        self.runner.side_effect = self.boot
        info = self.invoke("prepare", "--dxvk", "--vkd3d")
        names = set(helper.DXVK + helper.VKD3D)
        self.assertEqual(set(info["dlls"]), names)
        windows = self.prefix / "drive_c/windows"
        self.assertEqual({p.stem for p in windows.rglob("*.dll")}, names)
        self.assertFalse((windows / "syswow64").exists())
        self.assertEqual(info["environment"]["WINEDLLOVERRIDES"], ",".join(sorted(names)) + "=n")
        before = snapshot(self.prefix)
        self.invoke("prepare", "--dxvk", success=False)
        self.assertEqual(before, snapshot(self.prefix))
        self.assertEqual(self.runner.call_count, 2)

    def test_vkd3d_only_requires_dxgi_and_preserves_failed_prefix(self):
        self.graphics()

        def modified(command, env, cwd):
            self.boot(command, env, cwd)
            if command[-1] == "-i":
                system = self.prefix / "drive_c/windows/system32"
                self.assertEqual({p.stem for p in system.iterdir()}, {"dxgi", "d3d12", "d3d12core"})
                (system / "dxgi.dll").write_bytes(b"mock boot changed the dll")
        self.runner.side_effect = modified
        error = self.invoke("prepare", "--vkd3d", success=False)
        self.assertIn("dxgi", error)
        self.assertFalse((self.prefix / helper.MARKER).exists())
        self.bridge_stub()
        self.invoke("status", "--prefix", self.prefix, success=False)
        self.invoke("prepare", success=False)
        self.assertEqual(self.runner.call_count, 2)

    def test_reject_foreign_prefix_nested_path_and_symlink(self):
        mock_prefix(self.prefix)
        before = snapshot(self.prefix)
        self.invoke("prepare", success=False)
        foreign = self.prefix
        self.prefix = foreign / "new"
        self.invoke("prepare", success=False)
        self.prefix = self.base / "link"
        self.prefix.symlink_to(foreign, target_is_directory=True)
        self.invoke("prepare", success=False)
        self.assertEqual(before, snapshot(foreign))
        self.runner.assert_not_called()

    def test_bad_library_or_escaping_link_blocks_before_creation(self):
        self.graphics()
        lib = self.runtime / "dxvk/x64/d3d11.dll"
        lib.write_bytes(pe(b"\x4c\x01"))
        self.invoke("prepare", "--dxvk", success=False)
        lib.rename(self.base / "moved")
        lib.symlink_to(self.runtime / "dxvk/x64/dxgi.dll")
        self.invoke("prepare", "--dxvk", success=False)
        self.assertFalse(self.prefix.exists())
        self.runner.assert_not_called()

    def test_explicit_sources_only_and_new_profile_required(self):
        self.bridge_stub()
        mock_prefix(self.prefix)
        put(self.plugins / "A.dll", pe())
        put(self.plugins / "B.vst3", pe())
        self.invoke("sync", success=False)
        self.invoke("sync", "--vst2", self.plugins, success=False)
        self.invoke("sync", "--vst2", self.home, success=False)
        self.invoke("sync", "--vst2", self.plugins, "--vst3", self.plugins,
                    "--profile", self.home, success=False)
        (self.plugins / "link").symlink_to(self.home)
        self.invoke("sync", "--vst2", self.plugins, "--vst3", self.plugins, success=False)
        self.runner.assert_not_called()

    def test_unconfirmed_profile_aborts_before_sync(self):
        self.bridge_stub()
        mock_prefix(self.prefix)
        put(self.plugins / "A.dll", pe())
        self.runner.side_effect = lambda *args: ""
        self.invoke("sync", "--vst2", self.plugins, "--profile", self.profile, success=False)
        self.assertEqual(self.runner.call_count, 1)
        self.assertEqual(self.runner.call_args.args[0][1], "add")

    def test_missing_outputs_even_on_zero_exit_are_an_error(self):
        self.bridge_stub()
        mock_prefix(self.prefix)
        put(self.plugins / "A.dll", pe())

        def controller(argv, env, cwd):
            if argv[1] == "add":
                config = cwd / "config/yabridgectl/config.toml"
                data = config.read_text().replace("plugin_dirs = []",
                                                  f"plugin_dirs = [{json.dumps(str(argv[2]))}]")
                config.write_text(data)
            return ""
        self.runner.side_effect = controller
        self.invoke("sync", "--vst2", self.plugins, "--profile", self.profile, success=False)
        self.assertFalse((self.profile / "profile.json").exists())
        self.assertEqual(self.runner.call_args_list[-1].args[0][1:], ["sync", "--no-verify"])
        env = self.runner.call_args_list[-1].args[1]
        self.assertNotIn("WINEPREFIX", env)
        self.assertNotIn("DISPLAY", env)
        self.assertEqual(list(Path(env["PATH"]).iterdir()), [])

    def proton_layout(self, layout="files"):
        self.script = self.base / "Proton Test/proton"
        self.dist = self.script.parent / layout
        self.compat = self.base / "compatdata/314159"
        self.prefix = self.compat / "pfx"
        self.plugins = self.prefix / "drive_c/Program Files/Effects"
        mock_prefix(self.prefix)
        (self.prefix / "dosdevices/c:").symlink_to("../drive_c")
        put(self.compat / "version", b"test-1\n")
        put(self.script, b"#!/usr/bin/python3\n# STEAM_COMPAT_DATA_PATH\nraise SystemExit(90)\n", True)
        for name in ("bin/wine", "bin/wine64", "bin/wineserver", "lib64/wine/x86_64-unix/ntdll.so"):
            put(self.dist / name, self.elf + name.encode(), True)
        self.selection = ["--wine", self.script]
        self.options = [*self.selection, "--profile", self.profile, "--vst2", self.plugins]

    def test_proton_status_and_both_dry_runs_are_read_only(self):
        self.bridge_stub()
        self.graphics()
        before = snapshot(self.base)
        plan = self.invoke("prepare", "--dry-run", "--dxvk")
        self.assertEqual(plan["commands"][0], [str(self.wine), "wineboot.exe", "-i"])
        self.assertEqual(snapshot(self.base), before)
        self.proton_layout()
        put(self.plugins / "Keys.dll", pe())
        before = snapshot(self.base)
        with patch("subprocess.run", side_effect=AssertionError("unexpected process")):
            check = self.invoke("status", *self.selection, "--prefix", self.prefix)
            self.assertTrue(check["dry_run"])
            self.assertEqual(check["checks"]["wine"]["value"][0], str(self.dist / "bin/wine64"))
            self.assertEqual(check["checks"]["proton"]["value"]["prefix_version"], "test-1")
            plan = self.invoke("sync", *self.options, "--loader", self.dist / "bin/wine", "--dry-run")
            self.assertEqual(plan["environment"], {
                "WINEPREFIX": str(self.prefix), "WINELOADER": str(self.dist / "bin/wine"),
                "WINESERVER": str(self.dist / "bin/wineserver"),
                "WINEDLLPATH": str(self.dist / "lib64/wine"),
            })
            self.assertEqual(plan["targets"], [str(self.plugins / "Keys.dll")])
            self.assertNotIn(str(self.script), plan["environment"].values())
            self.assertNotIn("STEAM_COMPAT_DATA_PATH", plan["environment"])
        self.assertEqual(before, snapshot(self.base))
        self.runner.assert_not_called()

    def test_old_dist_and_internal_loader_symlink(self):
        self.proton_layout("dist")
        self.bridge_stub()
        loader = self.dist / "bin/wine64"
        loader.rename(self.dist / "bin/unused")
        loader.symlink_to("wine")
        result = self.invoke("status", "--proton", self.script, "--prefix", self.prefix,
                             "--wine", loader, "--dry-run")
        self.assertEqual(result["checks"]["wine"]["value"][0], str(self.dist / "bin/wine"))
        self.runner.assert_not_called()

    def test_proton_never_falls_back_to_bundle_or_external_wine(self):
        self.proton_layout()
        self.bridge_stub()
        for candidate in (self.script, self.wine, self.dist / "bin/wineserver"):
            result = self.invoke("status", *self.selection, "--prefix", self.prefix,
                                 "--loader", candidate, success=False)
            self.assertIn("Proton", result["checks"]["proton"]["reason"])
        self.invoke("status", "--prefix", self.prefix, success=False)
        self.invoke("status", *self.selection, success=False)
        self.invoke("sync", "--vst2", self.plugins, success=False)
        loader = self.dist / "bin/wine64"
        loader.rename(self.dist / "bin/old")
        loader.symlink_to(self.wine)
        self.invoke("status", *self.selection, "--prefix", self.prefix, success=False)
        self.invoke("sync", *self.options, success=False)
        self.assertFalse(self.profile.exists())
        self.runner.assert_not_called()

    def test_proton_files_wins_over_stale_dist_and_missing_wine64(self):
        self.proton_layout("dist")
        self.bridge_stub()
        status = ["status", *self.selection, "--prefix", self.prefix]
        (self.dist / "bin/wine64").rename(self.dist / "bin/unused")
        report = self.invoke(*status)
        self.assertEqual(report["checks"]["wine"]["value"][0], str(self.dist / "bin/wine"))
        (self.script.parent / "files").mkdir()
        self.assertIn("files/bin", self.invoke(*status, success=False)["checks"]["proton"]["reason"])
        self.runner.assert_not_called()

    def test_proton_missing_components_and_architecture(self):
        self.proton_layout()
        self.bridge_stub()
        for path, replacement in [
            (self.script, b"#!/bin/sh\nexit 0"),
            (self.compat / "version", b" \n"),
            (self.prefix / "system.reg", b"#arch=win32\n"),
            (self.dist / "bin/wine64", b"#!/bin/sh\nexit 0"),
            (self.dist / "bin/wineserver", b"not ELF"),
            (self.dist / "bin/wineserver", self.elf[:64]),
            (self.dist / "lib64/wine/x86_64-unix/ntdll.so", b"bad"),
        ]:
            with self.subTest(path=path):
                data = path.read_bytes()
                path.write_bytes(replacement)
                result = self.invoke("status", *self.selection, "--prefix", self.prefix, success=False)
                self.assertFalse(result["checks"]["proton"]["ok"])
                path.write_bytes(data)
        (self.prefix / "dosdevices/c:").rename(self.prefix / "dosdevices/bad")
        (self.prefix / "dosdevices/c:").symlink_to(self.home)
        self.invoke("sync", *self.options, success=False)
        self.runner.assert_not_called()

    def test_proton_forbids_creation_and_writes_in_compatdata(self):
        self.proton_layout()
        self.bridge_stub()
        put(self.plugins / "Keys.dll", pe())
        before = snapshot(self.base)
        self.invoke("prepare", *self.selection, "--dxvk", success=False)
        self.invoke("sync", *self.selection, "--vst2", self.plugins, success=False)
        for dest in (self.compat / "profile", self.compat.parent / "profile",
                     self.script.parent / "profile", self.prefix / "new"):
            self.invoke("sync", *self.selection, "--vst2", self.plugins, "--profile", dest, success=False)
        self.prefix = self.base / "compatdata/1/pfx"
        self.invoke("prepare", *self.selection, success=False)
        self.invoke("prepare", success=False)
        self.assertEqual(snapshot(self.base), before)
        self.runner.assert_not_called()

    def test_proton_failed_controller_rolls_back_only_fresh_directory(self):
        self.proton_layout()
        self.bridge_stub()
        put(self.plugins / "Keys.dll", pe())
        put(self.base / "prior/profile.json", b"keep existing profile")
        before = snapshot(self.base)

        def fail(argv, env, cwd):
            self.assertEqual(argv[0], self.bridge / "yabridgectl")
            (cwd / "partial").symlink_to(self.prefix, target_is_directory=True)
            raise helper.Problem("synthetic controller failure")

        self.runner.side_effect = fail
        error = self.invoke("sync", *self.options, success=False)
        self.assertIn("отменено", error)
        self.assertEqual(snapshot(self.base), before)
        self.invoke("sync", *self.selection, "--vst2", self.plugins, "--profile",
                    self.base / "prior", success=False)
        self.assertEqual(self.runner.call_count, 1)

    def native_controller(self):
        if not Path("/usr/bin/x86_64-w64-mingw32-gcc").is_file():
            self.skipTest("Need MinGW for synthetic PE files")
        self.bridge.mkdir(parents=True)
        for name in (*helper.LIBS, "yabridgectl", "yabridge-host.exe", "yabridge-host.exe.so"):
            source = Path("/usr/lib" if name in helper.LIBS else "/usr/bin") / name
            if not source.is_file():
                self.skipTest(f"Missing {source}")
            shutil.copy(source, self.bridge / name)
        bundle = self.plugins / "Pad.vst3/Contents"
        put(bundle / "Resources/blank.txt", b"synthetic resource")
        for dst, symbol in [(self.plugins / "Keys.dll", "VSTPluginMain"),
                            (bundle / "x86_64-win/Pad.vst3", "GetPluginFactory")]:
            dst.parent.mkdir(parents=True, exist_ok=True)
            subprocess.run(["/usr/bin/x86_64-w64-mingw32-gcc", "-shared", "-nostdlib",
                            "-Wl,--entry,0", "-x", "c", "-", "-o", dst],
                           input=f"__declspec(dllexport) void* {symbol}(void){{return 0;}}",
                           text=True, check=True, cwd=self.base,
                           env={"PATH": "/usr/bin", "HOME": str(self.base), "TMPDIR": str(self.base)})
        self.guard.stop()

    def test_real_controller_isolated_flat_and_bundle(self):
        mock_prefix(self.prefix)
        self.native_controller()
        before = snapshot(self.prefix)
        args = ["--vst2", self.plugins, "--vst3", self.plugins]
        result = self.invoke("sync", *args, "--profile", self.profile)
        self.assertEqual(set(result["scan"]), {"vst2", "vst3"})
        self.assertEqual(result["plugins"], 2)
        self.assertEqual(snapshot(self.prefix), before)
        config = self.profile / "config/yabridgectl/config.toml"
        settings = tomllib.loads(config.read_text(encoding="utf-8"))
        self.assertEqual(settings["plugin_dirs"], [str(self.plugins)])
        self.assertTrue(settings["no_verify"])
        self.assertEqual(settings["yabridge_home"], str(self.bridge))
        self.assertEqual(settings["vst2_location"], "centralized")
        prior = snapshot(self.profile)
        self.invoke("sync", *args, "--profile", self.profile, success=False)
        second = self.invoke("sync", *args)
        self.assertNotEqual(second["profile"], str(self.profile))
        self.assertEqual(snapshot(self.profile), prior)
        self.assertEqual(snapshot(self.prefix), before)
        check = ["--prefix", self.prefix, "--profile", self.profile]
        with patch.object(helper, "run", side_effect=AssertionError("unexpected process")):
            self.assertEqual(self.invoke("status", *check)["checks"]["profile"]["value"]["plugins"], 2)
            (self.plugins / "Keys.dll").rename(self.plugins / "Moved.dll")
            status = self.invoke("status", *check, success=False)
            self.assertFalse(status["checks"]["profile"]["ok"])

    def test_proton_profile_search_paths_and_host_links(self):
        self.proton_layout()
        self.native_controller()
        synced = self.invoke("sync", *self.options, "--vst3", self.plugins)
        check = ["status", *self.selection, "--prefix", self.prefix, "--profile", self.profile]
        profile = self.profile / "profile.json"
        for key in ("prepend_path", "XDG_DATA_HOME", "XDG_CONFIG_HOME"):
            profile.write_text(json.dumps({**synced, key: str(self.home)}))
            self.assertFalse(self.invoke(*check, success=False)["checks"]["profile"]["ok"])
        profile.write_text(json.dumps(synced))
        self.invoke(*check)
        host = self.profile / "data/yabridge/yabridge-host.exe"
        host.rename(host.with_name("old"))
        host.symlink_to(self.script)
        self.assertFalse(self.invoke(*check, success=False)["checks"]["profile"]["ok"])

    def test_proton_native_sync_recheck_and_rollback_on_update(self):
        self.proton_layout()
        self.native_controller()
        before = snapshot(self.compat)
        installation = snapshot(self.script.parent)
        options = [*self.options, "--vst3", self.plugins]
        run = helper.run
        calls = []

        def controller(argv, env, cwd):
            self.assertEqual(argv[0], self.bridge / "yabridgectl")
            self.assertNotIn("WINELOADER", env)
            self.assertNotIn("WINEPREFIX", env)
            self.assertNotIn("STEAM_COMPAT_DATA_PATH", env)
            calls.append(argv[1:])
            return run(argv, env, cwd)

        with patch.object(helper, "run", side_effect=controller):
            synced = self.invoke("sync", *options)
        self.assertEqual(calls, [["add", self.plugins], ["sync", "--no-verify"]])
        self.assertEqual(synced["environment"]["WINELOADER"], str(self.dist / "bin/wine64"))
        self.assertEqual(synced["plugins"], 2)
        self.assertEqual(snapshot(self.compat), before)
        self.assertEqual(snapshot(self.script.parent), installation)
        prior = snapshot(self.profile)
        check = ["--prefix", self.prefix, "--profile", self.profile, "--proton", self.script]
        self.invoke("status", *check)
        self.invoke("status", *check, "--loader", self.dist / "bin/wine", success=False)
        loader = self.dist / "bin/wine64"
        original = loader.read_bytes()
        loader.write_bytes(original + b"update")
        self.invoke("status", *check, success=False)
        loader.write_bytes(original)

        def updating(argv, env, cwd):
            result = controller(argv, env, cwd)
            if argv[1] == "sync":
                (self.compat / "version").write_text("test-2")
            return result

        candidate = self.base / "new"
        with patch.object(helper, "run", side_effect=updating):
            self.invoke("sync", *self.selection, "--profile", candidate, "--vst2", self.plugins,
                        "--vst3", self.plugins, success=False)
        self.assertFalse(candidate.exists())
        self.assertEqual(snapshot(self.profile), prior)
        self.invoke("status", *check, success=False)
        (self.compat / "version").write_bytes(before["version"])
        self.invoke("status", *check)
        self.assertEqual(snapshot(self.compat), before)


if __name__ == "__main__":
    unittest.main()
