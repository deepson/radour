#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Synthetic profiles only. Mock every process, including the controller."""
from contextlib import redirect_stdout, redirect_stderr
import io
import json
import os
from pathlib import Path
import shutil
import stat
import struct
import subprocess
import tempfile
import unittest
from unittest.mock import Mock, patch

import profile_launch as launch
from test_windows_vst import mock_prefix, pe, put

vst = launch.vst


def snapshot(folder):
    result = {}
    for p in folder.rglob("*"):
        content = p.readlink() if p.is_symlink() else p.read_bytes() if p.is_file() else None
        result[p.relative_to(folder)] = (p.lstat().st_mode, content)
    return result


def controller(command, env, cwd):
    # Feed the unmodified sync() a real config update and the two layouts
    # expected from yabridgectl. Never invoke the controller or any loader.
    config = cwd / "config/yabridgectl/config.toml"
    if command[1] == "add":
        config.write_text(config.read_text().replace(
            "plugin_dirs = []", f"plugin_dirs = [{json.dumps(str(command[2]))}]"))
        return ""
    if command[1:] != ["sync", "--no-verify"]:
        raise AssertionError(command)
    import tomllib
    settings = tomllib.loads(config.read_text())
    source = Path(settings["plugin_dirs"][0])
    lib = Path(settings["yabridge_home"])
    for kind, wrapper, link, plugin in (
        ("vst2", ".vst/yabridge/Keys.so", ".vst/yabridge/Keys.dll", "Keys.dll"),
        ("vst3", ".vst3/yabridge/Pad.vst3/Contents/x86_64-linux/Pad.so",
         ".vst3/yabridge/Pad.vst3/Contents/x86_64-win/Pad.vst3", "Pad.vst3"),
    ):
        put(cwd / "home" / wrapper, (lib / f"libyabridge-chainloader-{kind}.so").read_bytes())
        dst = cwd / "home" / link
        dst.parent.mkdir(parents=True, exist_ok=True)
        dst.symlink_to(source / plugin)
    return "synthetic"


class LaunchTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.base = Path(temp.name).resolve()
        self.root = self.base / "Studio Test"
        self.host = self.root / launch.HOST
        self.bridge = self.root / "runtime/yabridge"
        self.wine = self.root / "runtime/wine/bin/wine"
        self.custom = self.base / "Custom Wine/bin/wine64"
        self.proton = self.base / "Proton/proton"
        self.elf = bytearray(120)
        self.elf[:6] = b"\x7fELF\x02\x01"
        struct.pack_into("<HH", self.elf, 16, 3, 62)
        struct.pack_into("<Q", self.elf, 32, 64)
        struct.pack_into("<HHH", self.elf, 52, 64, 56, 1)
        # Structural placeholders with no loadable program segment.
        for binary in (self.host, self.wine, self.custom, self.wine.with_name("wineserver"),
                       self.custom.with_name("wineserver")):
            put(binary, self.elf + binary.name.encode(), True)
        for name in (*vst.LIBS, "yabridgectl", "yabridge-host.exe.so"):
            put(self.bridge / name, self.elf + name.encode(), True)
        put(self.bridge / "yabridge-host.exe", b"#!/bin/sh\n# WINELOADER\nexit 99\n", True)
        self.host_sha = vst.digest(self.host)
        self.spawn = self.enterContext(patch.object(subprocess, "Popen",
                                                    side_effect=AssertionError("unexpected spawn")))
        self.enterContext(patch.object(vst, "run", side_effect=controller))
        self.enterContext(patch.dict(os.environ, HOME=str(self.base / "unrelated"),
                                     WINEPREFIX="/not-used", WINELOADER="/wrong", WINESERVER="/wrong",
                                     LD_PRELOAD="wrong.so", XDG_CONFIG_HOME="/wrong", DISPLAY=":77",
                                     STEAM_COMPAT_DATA_PATH="/wrong", WINEDLLOVERRIDES="bad=n"))
        self.env = dict(os.environ)
        self.first = self.sync("A")

    def tearDown(self):
        self.assertEqual(self.env, dict(os.environ))

    def sync(self, name, wine=None, prefix=None):
        folder = self.base / ("Revision " + name)
        args = ["sync", "--root", self.root, "--profile", folder]
        if wine:
            args += ["--wine", wine]
        if not prefix:
            prefix = self.base / ("Prefix " + name)
            if wine == self.proton:
                put(wine, b"#!/bin/sh\n# STEAM_COMPAT_DATA_PATH\nexit 99\n", True)
                for file in ("bin/wine64", "bin/wineserver", "lib64/wine/x86_64-unix/ntdll.so"):
                    put(wine.parent / "files" / file, self.elf, True)
                prefix = self.base / "compatdata/1/pfx"
                put(prefix.parent / "version", b"mock-1\n")
            mock_prefix(prefix)
            if wine == self.proton:
                (prefix / "dosdevices/c:").symlink_to("../drive_c")
            for file in ("Keys.dll", "Pad.vst3"):
                put(prefix / "drive_c/FX" / file, pe())
        args += ["--prefix", prefix, "--vst2", prefix / "drive_c/FX", "--vst3", prefix / "drive_c/FX"]
        with redirect_stdout(io.StringIO()):
            self.assertEqual(vst.main(list(map(str, args))), 0)
        return folder

    def cli(self, *args, code=0):
        out = io.StringIO()
        with redirect_stdout(out):
            self.assertEqual(launch.main(["--root", str(self.root), *map(str, args)]), code,
                             out.getvalue())
        return json.loads(out.getvalue())

    def approved(self, *folders):
        return {p: vst.digest(p / "profile.json") for p in folders}

    def test_preview_multi_profile_read_only_stable_and_minimal(self):
        second = self.sync("Второй", self.custom)
        self.host.rename(self.base / "uninstalled")
        before = snapshot(self.base)
        args = ("--profile", self.first, "--profile", second / "profile.json")
        result = self.cli(*args)
        self.assertTrue(result["dry_run"])
        self.assertFalse(result["host_present"])
        self.assertEqual(result, self.cli(*args, "--dry-run"))
        self.assertEqual(before, snapshot(self.base))
        self.spawn.assert_not_called()
        a, b = result["processes"]
        for job, folder, loader, prefix in ((a, self.first, self.wine, "Prefix A"),
                                            (b, second, self.custom, "Prefix Второй")):
            env = job["environment"]
            self.assertEqual(env["WINEPREFIX"], str(self.base / prefix))
            self.assertEqual(env["WINELOADER"], str(loader))
            self.assertEqual(env["WINESERVER"], str(loader.with_name("wineserver")))
            self.assertEqual(env["PATH"], f"{self.bridge}:{loader.parent}:/usr/bin:/bin")
            self.assertEqual(job["report_directory"], str(folder / "state"))
            self.assertEqual(set(job["scan"]), {"vst2", "vst3"})
            self.assertEqual(job["plugins"], 2)
            for key, name in launch.PRIVATE.items():
                self.assertEqual(env[key], str(folder / name))
            for key in ("LD_PRELOAD", "DISPLAY", "STEAM_COMPAT_DATA_PATH", "WINEDLLOVERRIDES"):
                self.assertNotIn(key, env)

    def test_cli_never_accepts_an_executable_or_trailing_arguments(self):
        for arg in ("--host", "--run", "--", "--command"):
            with self.assertRaises(SystemExit), redirect_stderr(io.StringIO()):
                self.cli("--profile", self.first, arg, self.host)
        self.spawn.assert_not_called()

    def test_proton_is_direct_wine_and_stale_version_is_blocked(self):
        folder = self.sync("Proton", self.proton)
        env = self.cli("--profile", folder)["processes"][0]["environment"]
        self.assertEqual(env["WINELOADER"], str(self.proton.parent / "files/bin/wine64"))
        self.assertEqual(env["WINEDLLPATH"], str(self.proton.parent / "files/lib64/wine"))
        self.assertNotIn("STEAM_COMPAT_DATA_PATH", env)
        (self.base / "compatdata/1/version").write_text("mock-2")
        self.cli("--profile", folder, code=1)
        self.spawn.assert_not_called()

    def test_same_prefix_even_with_different_loader_rejected(self):
        other = self.sync("B", self.custom, self.base / "Prefix A")
        for duplicate in (self.first / "profile.json", other):
            self.cli("--profile", self.first, "--profile", duplicate, code=1)
        self.spawn.assert_not_called()

    def test_redirected_wrapper_or_xdg_and_public_profile_rejected(self):
        folder = self.first
        folder.chmod(0o755)
        self.cli("--profile", folder, code=1)
        folder.chmod(0o700)
        (folder / "state").rename(folder / "old")
        (folder / "state").symlink_to(folder / "old")
        self.cli("--profile", folder, code=1)
        (folder / "state").unlink()
        (folder / "old").rename(folder / "state")
        dll = folder / "home/.vst/yabridge/Keys.dll"
        dll.rename(self.base / "old-link")
        dll.symlink_to(self.base / "Prefix A/drive_c/FX/Pad.vst3")
        self.cli("--profile", folder, code=1)
        self.spawn.assert_not_called()

    def test_local_group_and_duplicate_wrapper_rejected(self):
        wrappers = self.first / "home/.vst/yabridge"
        config = wrappers / "yabridge.toml"
        config.write_text('["Keys.so"]\ngroup = ""\n')
        self.assertIn("группиров", self.cli("--profile", self.first, code=1)["error"])
        config.write_text('["Keys.so"]\nframe_rate = 30\n')
        self.cli("--profile", self.first)
        shutil.copy(wrappers / "Keys.so", wrappers / "Copy.so")
        (wrappers / "Copy.dll").symlink_to((wrappers / "Keys.dll").resolve())
        self.cli("--profile", self.first, code=1)
        self.spawn.assert_not_called()

    def test_only_verified_dll_overrides_survive(self):
        prefix = self.base / "Prefix A"
        dll = prefix / "drive_c/windows/system32/dxgi.dll"
        put(dll, pe())
        vst.write_new(prefix / vst.MARKER, {"prefix": str(prefix), "wine": str(self.wine),
                                           "dlls": {"dxgi": vst.digest(dll)}})
        folder = self.sync("DX", prefix=prefix)
        env = self.cli("--profile", folder)["processes"][0]["environment"]
        self.assertEqual(env["WINEDLLOVERRIDES"], "dxgi=n")
        dll.write_bytes(b"changed")
        self.cli("--profile", folder, code=1)
        self.spawn.assert_not_called()

    def test_bad_json_environment_and_search_path(self):
        profile = self.first / "profile.json"
        original = json.loads(profile.read_bytes())
        for fields in ({"environment": {**original["environment"], "LD_PRELOAD": "/wrong"}},
                       {"environment": {**original["environment"], "WINESERVER": str(self.host)}},
                       {"prepend_path": ["/tmp"]}, {"scan": {"vst2": str(self.base)}},
                       {"root": "/other"}, {"proton": []}, {"environment": None}):
            profile.write_text(json.dumps({**original, **fields}))
            self.cli("--profile", self.first, code=1)
        profile.write_text('{"root":"bad","root":"second"}')
        self.assertIn("Повторный", self.cli("--profile", self.first, code=1)["error"])
        self.spawn.assert_not_called()

    def test_pins_required_and_batch_checked_before_reports(self):
        second = self.sync("B", self.custom)
        both = self.approved(self.first, second)
        for approved, digest in ((both, "bad"), ({**both, second: None}, self.host_sha)):
            with self.assertRaises(ValueError), launch.hosts(self.root, approved, host_sha256=digest):
                self.fail()
        (second / "profile.json").write_bytes((second / "profile.json").read_bytes() + b"\n")
        with self.assertRaises(ValueError), launch.hosts(self.root, both, host_sha256=self.host_sha):
            self.fail()
        self.assertEqual(list((self.first / "state").iterdir()), [])
        self.spawn.assert_not_called()

    def test_host_must_be_fixed_native_file(self):
        self.host.rename(self.base / "old")
        self.host.symlink_to(self.base / "old")
        with self.assertRaises(vst.Problem), launch.hosts(
                self.root, self.approved(self.first), host_sha256=self.host_sha):
            self.fail()
        self.host.unlink()
        put(self.host, b"#!/bin/sh\nexit 99", True)
        with self.assertRaises(vst.Problem), launch.hosts(
                self.root, self.approved(self.first), host_sha256=vst.digest(self.host)):
            self.fail()
        self.spawn.assert_not_called()

    def test_scope_separate_reports_fixed_argv_and_no_double_start(self):
        second = self.sync("B", self.custom)
        both = self.approved(self.first, second)
        children = [Mock(), Mock()]
        for child in children:
            child.poll.return_value = None

        def spawn(argv, **kwargs):
            index = self.spawn.call_count - 1
            folder = (self.first, second)[index]
            self.assertEqual(argv, [str(self.host), "--profile-v1", str(folder / "profile.json"),
                                    "--sha256", both[folder]])
            self.assertFalse(kwargs["shell"])
            self.assertEqual(kwargs["cwd"], folder)
            self.assertEqual(kwargs["env"]["HOME"], str(folder / "home"))
            fd, = kwargs["pass_fds"]
            self.assertEqual(kwargs["executable"], f"/proc/self/fd/{fd}")
            self.assertTrue(os.path.samestat(os.fstat(fd), self.host.stat()))
            kwargs["stdout"].write(folder.name.encode())
            return children[index]

        self.spawn.side_effect = spawn
        with launch.hosts(self.root, both, host_sha256=self.host_sha) as running:
            self.assertEqual(len(running), 2)
            with self.assertRaises(ValueError), launch.hosts(
                    self.root, self.approved(self.first), host_sha256=self.host_sha):
                self.fail()
            for item in running:
                self.assertEqual(item.report.parent, item.profile / "state")
                self.assertEqual(stat.S_IMODE(item.report.stat().st_mode), 0o600)
                header, output = item.report.read_text().splitlines()
                self.assertEqual(json.loads(header)["sha256"], both[item.profile])
                self.assertEqual(output, item.profile.name)
                item.process.terminate.assert_not_called()
        for child in children:
            child.terminate.assert_called_once()
            child.wait.assert_called_once()
        self.assertEqual(self.spawn.call_count, 2)

    def test_immediate_exit_is_an_error_and_keeps_diagnostics(self):
        child = Mock()
        child.poll.return_value = 22
        self.spawn.side_effect = [child]
        with self.assertRaises(ValueError) as failed, launch.hosts(
                self.root, self.approved(self.first), host_sha256=self.host_sha):
            self.fail()
        log, = (self.first / "state").iterdir()
        self.assertIn(str(log), str(failed.exception))
        self.assertEqual(json.loads(log.read_bytes())["profile"], str(self.first))
        child.terminate.assert_not_called()

    def test_partial_failure_stops_first_host_and_unlocks(self):
        second = self.sync("B", self.custom)
        first = Mock()
        first.poll.return_value = None
        first.wait.side_effect = [subprocess.TimeoutExpired("synthetic", 3), 0]
        self.spawn.side_effect = [first, OSError("synthetic failure")]
        with self.assertRaises(OSError), launch.hosts(
                self.root, self.approved(self.first, second), host_sha256=self.host_sha):
            self.fail()
        first.kill.assert_called_once()
        prior, = (self.first / "state").iterdir()
        again = Mock()
        again.poll.return_value = None
        self.spawn.side_effect = [again]
        with launch.hosts(self.root, self.approved(self.first), host_sha256=self.host_sha) as running:
            self.assertNotEqual(prior, running[0].report)
            self.assertTrue(prior.is_file())


if __name__ == "__main__":
    unittest.main()
