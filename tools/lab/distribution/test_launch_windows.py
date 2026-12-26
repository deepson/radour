#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Use the real read-only status helper in a fake installation. No DAW, Wine or host."""
import argparse
from contextlib import redirect_stderr, redirect_stdout
import fcntl
import hashlib
import io
import json
import os
from pathlib import Path
import shutil
import struct
import subprocess
import tempfile
import tomllib
import unittest
from unittest.mock import patch

import launch_windows
from test_windows_vst import mock_prefix, pe, put
import windows_vst as vst


START = b"""#!/bin/bash
set -eu
base="${0%/start.sh}"
export ARDOUR_DLL_PATH="$base/lib/ardour9"
export LD_LIBRARY_PATH="$ARDOUR_DLL_PATH${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
printf 'called' > "$base/started"
exec /usr/bin/python3 -IB -c 'import json,os,sys; print(json.dumps([dict(os.environ),sys.argv[1:]]))' "$@"
"""


def mock_controller(command, env, cwd):
    config = cwd / "config/yabridgectl/config.toml"
    settings = tomllib.loads(config.read_text())
    if command[1] == "add":
        old = settings["plugin_dirs"]
        config.write_text(config.read_text().replace(json.dumps(old), json.dumps([*old, str(command[2])]), 1))
        return ""
    if command[1:] != ["sync", "--no-verify"]:
        raise AssertionError(command)
    for path in settings["plugin_dirs"]:
        if path.endswith("VstPlugins"):
            kind = "vst2"
            wrapper = cwd / "home/.vst/yabridge/Keys.so"
            link = wrapper.with_suffix(".dll")
            target = Path(path) / "Keys.dll"
        else:
            kind = "vst3"
            bundle = cwd / "home/.vst3/yabridge/Pad.vst3/Contents"
            wrapper = bundle / "x86_64-linux/Pad.so"
            link = bundle / "x86_64-win/Pad.vst3"
            target = Path(path) / "Pad.vst3"
        lib = Path(settings["yabridge_home"]) / f"libyabridge-chainloader-{kind}.so"
        put(wrapper, lib.read_bytes())
        link.parent.mkdir(parents=True, exist_ok=True)
        link.symlink_to(target)
    return ""


def snapshot(folder):
    return {p.relative_to(folder): (p.readlink() if p.is_symlink() else
                                    p.read_bytes() if p.is_file() else None)
            for p in folder.rglob("*")}


class StudioTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.base = Path(temp.name).resolve()
        self.root = self.base / "Studio Test"
        self.lib = self.root / "lib/ardour9"
        self.lib.mkdir(parents=True)
        self.tool = self.lib / "dawlab-launch-windows"
        self.helper = self.lib / "dawlab-windows-vst"
        for source, dest in ((launch_windows.__file__, self.tool), (vst.__file__, self.helper)):
            shutil.copyfile(source, dest)
            dest.chmod(0o700)
        self.starter = self.root / "start.sh"
        put(self.starter, START, True)
        self.started = self.root / "started"
        self.home = self.base / "Home"
        self.data = self.home / "Data"
        self.config = self.home / "Config"
        put(self.config / "dawlab9/config", b"private settings")
        self.env = {
            "PATH": "/unrelated", "HOME": str(self.home), "XDG_DATA_HOME": str(self.data),
            "XDG_CONFIG_HOME": str(self.config), "XDG_CACHE_HOME": str(self.home / "Cache"),
            "XDG_RUNTIME_DIR": str(self.home / "Run"), "DISPLAY": ":77", "PIPEWIRE_REMOTE": "lab",
            "LANG": "C.UTF-8", "LD_LIBRARY_PATH": "/foreign", "WINEPREFIX": "/foreign",
            "WINESERVER": "/foreign", "WINELOADER": "/foreign", "WINEDLLPATH": "/foreign",
            "WINEDLLOVERRIDES": "bad=n", "WINEARCH": "win32", "BASH_ENV": "/nonexistent",
            "STEAM_COMPAT_DATA_PATH": "/foreign", "YABRIDGE_DEBUG_FILE": "/foreign",
            "LXVST_PATH": "/native/vst:/native/vst", "VST3_PATH": "/native/vst3",
            "DAWLAB_WINDOWS_VST3": "/foreign", "ARDOUR_DLL_PATH": "/foreign",
            "LAB_TEST_PRIVATE": "do-not-echo", "ARDOUR_NO_AUTOCONNECT": "1",
        }
        self.wine = self.root / "runtime/wine/bin/wine"
        self.bridge = self.root / "runtime/yabridge"
        self.elf = bytearray(120)
        self.elf[:6] = b"\x7fELF\x02\x01"
        struct.pack_into("<HH", self.elf, 16, 3, 62)
        struct.pack_into("<Q", self.elf, 32, 64)
        struct.pack_into("<HHH", self.elf, 52, 64, 56, 1)
        for file in ("wine", "wineserver"):
            put(self.wine.with_name(file), self.elf, True)
        for name in (*vst.LIBS, "yabridgectl", "yabridge-host.exe.so"):
            put(self.bridge / name, self.elf + name.encode(), True)
        put(self.bridge / "yabridge-host.exe", b"#!/bin/sh\n# WINELOADER\nexit 99\n", True)
        self.prefix = self.data / "dawlab9/windows/default/pfx"
        self.options = []

    def revision(self, kinds=("vst2", "vst3"), *, dxvk=False):
        mock_prefix(self.prefix)
        if self.wine.name == "proton":
            put(self.prefix.parent / "version", b"test-1")
            (self.prefix / "dosdevices/c:").symlink_to("../drive_c")
            put(self.wine, b"#!/bin/sh\n# STEAM_COMPAT_DATA_PATH\nexit 99\n", True)
            for file in ("bin/wine64", "bin/wineserver", "lib64/wine/x86_64-unix/ntdll.so"):
                put(self.wine.parent / "files" / file, self.elf, True)
        if dxvk:
            dll = self.prefix / "drive_c/windows/system32/dxgi.dll"
            put(dll, pe())
            vst.write_new(self.prefix / vst.MARKER, {"prefix": str(self.prefix), "wine": str(self.wine),
                                                    "dlls": {"dxgi": vst.digest(dll)}})
        key = hashlib.sha256(f"{self.root}\0{self.prefix}\0{self.wine}".encode()).hexdigest()
        base = self.data / "dawlab9/windows/scan" / key
        base.mkdir(mode=0o700, parents=True)
        self.pointer = base / "current.json"
        self.folder = base / ("rev-" + "a" * 32)
        self.profile = self.folder / "profile.json"
        args = ["sync", "--root", self.root, "--profile", self.folder,
                "--prefix", self.prefix, "--wine", self.wine]
        for kind in kinds:
            name = "VstPlugins/Keys.dll" if kind == "vst2" else "VST3/Pad.vst3"
            target = self.prefix / "drive_c" / name
            put(target, pe())
            args.extend(["--" + kind, target.parent])
        with patch.object(vst, "run", side_effect=mock_controller), redirect_stdout(io.StringIO()):
            self.assertEqual(vst.main(list(map(str, args))), 0)
        self.publish()

    def publish(self):
        doc = json.loads(self.profile.read_bytes())
        self.sha = vst.digest(self.profile)
        self.pointer.write_text(json.dumps({"schema": 1, "sha256": self.sha,
                                            **{k: doc[k] for k in ("profile", "plugins", "scan")}}))
        self.confirm = ["--launch", "--confirm-sha256", self.sha]

    def invoke(self, *args, code=0):
        proc = subprocess.run([self.tool, *self.options, *args], env=self.env, cwd=self.base,
                              capture_output=True, timeout=10)
        self.assertEqual(proc.returncode, code, (proc.stdout, proc.stderr))
        if code:
            self.assertFalse(self.started.exists())
        if code == 2:
            return
        return json.loads(proc.stdout)

    def test_preview_no_writes_and_exact_launch(self):
        self.revision()
        before = snapshot(self.base)
        report = self.invoke()
        self.assertEqual(report, self.invoke("--dry-run", "--root", self.root))
        self.assertTrue(report["dry_run"])
        self.assertEqual(report["sha256"], self.sha)
        self.assertNotIn("do-not-echo", json.dumps(report))
        self.assertEqual(before, snapshot(self.base))
        env, args = self.invoke(*self.confirm)
        self.assertEqual(args, [])
        self.assertTrue(self.started.is_file())
        for key in ("HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_RUNTIME_DIR",
                    "DISPLAY", "PIPEWIRE_REMOTE", "ARDOUR_NO_AUTOCONNECT"):
            self.assertEqual(env[key], self.env[key])
        self.assertEqual(env["XDG_DATA_HOME"], str(self.data))
        self.assertEqual(env["DAWLAB_WINDOWS_DATA_HOME"], str(self.data))
        self.assertEqual(env["WINEPREFIX"], str(self.prefix))
        self.assertEqual(env["WINEDEBUG"], "-all")
        self.assertEqual(env["WINELOADER"], str(self.wine))
        self.assertEqual(env["WINESERVER"], str(self.wine.with_name("wineserver")))
        self.assertEqual(env["PATH"], f"{self.bridge}:{self.wine.parent}:/usr/bin:/bin")
        self.assertEqual(env["DAWLAB_YABRIDGE_LIBDIR"], str(self.bridge))
        self.assertEqual(env["LD_LIBRARY_PATH"], str(self.lib))
        for kind, key, tail in (("vst2", "LXVST_PATH", "/native/vst"),
                                ("vst3", "VST3_PATH", "/native/vst3")):
            path = report["scan"][kind]
            self.assertEqual(env[key], f"{path}:{tail}")
            self.assertEqual(env["DAWLAB_WINDOWS_" + kind.upper()], path)
        for key in ("WINEDLLPATH", "WINEARCH", "WINEDLLOVERRIDES", "STEAM_COMPAT_DATA_PATH",
                    "BASH_ENV", "YABRIDGE_DEBUG_FILE"):
            self.assertNotIn(key, env)
        for key, value in report["environment"].items():
            self.assertEqual(env[key], value)
        after = snapshot(self.base)
        after.pop(self.started.relative_to(self.base))
        self.assertEqual(before, after)

    def test_no_implicit_prefix_or_missing_pointer_fallback(self):
        self.invoke(code=1)
        self.revision()
        self.pointer.rename(self.base / "stale")
        self.invoke(*self.confirm, code=1)

    def test_confirm_required_no_cli_commands_or_foreign_root(self):
        self.revision()
        for args in (["--launch"], ["--launch", "--confirm-sha256", "abc"],
                     ["--confirm-sha256", self.sha], ["--dry-run", *self.confirm],
                     [*self.confirm, "--", "/bin/true"], ["--sync"]):
            self.invoke(*args, code=2)
        self.invoke("--root", self.base, *self.confirm, code=1)
        self.invoke("--wine", "", *self.confirm, code=1)
        self.invoke("--prefix", "", *self.confirm, code=1)
        self.invoke("--launch", "--confirm-sha256", "0" * 64, code=1)

    def test_internal_resume_guards_and_exec_failure(self):
        self.revision()
        mode = ["--resume-confirmed", "--confirm-sha256", self.sha]
        self.invoke("--resume-confirmed", code=2)
        self.invoke("--launch", *mode, code=2)
        self.invoke("--dry-run", *mode, code=2)
        self.invoke(*mode, code=1)
        call = [*mode, "--wine", self.wine, "--prefix", self.prefix]
        self.invoke(*call, "--root", self.root, code=1)
        for key in (launch_windows.SKIP, launch_windows.ORIGINAL):
            with patch.dict(self.env, {key: "already-resuming"}):
                self.invoke(*call, code=1)
        args = argparse.Namespace(root=None, prefix=self.prefix, wine=self.wine,
                                  launch=True, confirm_sha256=self.sha)
        with patch.object(launch_windows, "__file__", str(self.tool)), \
                patch.object(os, "execve", side_effect=OSError("test exec failed")) as execute:
            with self.assertRaisesRegex(OSError, "test exec failed"):
                launch_windows.execute(args, self.env, resume=True)
            execute.assert_called_once()
            self.assertEqual(execute.call_args.args[2]["WINEPREFIX"], str(self.prefix))

    def test_proton_and_custom_prefix(self):
        self.wine = self.base / "Proton/proton"
        self.prefix = self.base / "compatdata/1/pfx"
        self.revision(("vst3",))
        self.options = ["--wine", self.wine, "--prefix", self.prefix]
        env, _ = self.invoke(*self.confirm)
        self.assertEqual(env["WINELOADER"], str(self.wine.parent / "files/bin/wine64"))
        self.assertEqual(env["WINEDLLPATH"], str(self.wine.parent / "files/lib64/wine"))
        self.assertNotIn("STEAM_COMPAT_DATA_PATH", env)
        self.assertNotIn("DAWLAB_WINDOWS_VST2", env)
        self.assertEqual(env["LXVST_PATH"], "/native/vst")

    def test_default_xdg_verified_overrides_and_stale_paths(self):
        self.env.pop("XDG_CONFIG_HOME")
        self.env.pop("XDG_DATA_HOME")
        self.data = self.home / ".local/share"
        self.prefix = self.data / "dawlab9/windows/default/pfx"
        self.env["VST3_PATH"] = "/old/dawlab9/windows/scan/key/rev-1/home/.vst3/yabridge"
        self.env.pop("LXVST_PATH")
        self.env["LXVST_PLUGINS"] = "/native"
        self.revision(("vst2",), dxvk=True)
        env, _ = self.invoke(*self.confirm)
        self.assertEqual(env["XDG_DATA_HOME"], str(self.data))
        self.assertEqual(env["WINEDLLOVERRIDES"], "dxgi=n")
        self.assertEqual(env["LXVST_PATH"], env["DAWLAB_WINDOWS_VST2"] + ":/native")
        for key in ("XDG_CONFIG_HOME", "VST3_PATH", "DAWLAB_WINDOWS_VST3"):
            self.assertNotIn(key, env)

    def test_status_rejects_replaced_chainloader_even_with_good_digest(self):
        self.revision()
        (self.folder / "home/.vst/yabridge/Keys.so").write_bytes(b"modified")
        result = self.invoke(*self.confirm, code=1)
        self.assertIn("обёртка", result["error"])

    def test_duplicate_wrapper_without_profile_changes(self):
        self.revision()
        folder = self.folder / "home/.vst/yabridge"
        shutil.copy(folder / "Keys.so", folder / "Repeat.so")
        (folder / "Repeat.dll").symlink_to((folder / "Keys.dll").resolve())
        self.assertIn("повторная", self.invoke(*self.confirm, code=1)["error"])

    def test_change_in_active_revision_requires_new_confirmation(self):
        self.revision()
        old = self.confirm
        updated = self.pointer.parent / ("rev-" + "b" * 32)
        shutil.copytree(self.folder, updated, symlinks=True)
        self.profile = updated / "profile.json"
        self.profile.write_text(self.profile.read_text().replace(str(self.folder), str(updated)))
        self.publish()
        self.invoke(*old, code=1)
        self.assertEqual(self.invoke()["profile"], str(updated))
        env, _ = self.invoke(*self.confirm)
        self.assertEqual(env["XDG_DATA_HOME"], str(self.data))

    def test_pointer_and_profile_drift(self):
        self.revision()
        raw = self.pointer.read_bytes()
        for field in ({"schema": True}, {"sha256": "0"*64}, {"profile": str(self.base)},
                      {"scan": {}}, {"plugins": 3}, {"unknown": "value"}):
            self.pointer.write_text(json.dumps({**json.loads(raw), **field}))
            self.invoke(*self.confirm, code=1)
        self.pointer.write_bytes(raw)
        self.profile.write_bytes(self.profile.read_bytes() + b"\n")
        self.invoke(*self.confirm, code=1)
        self.invoke(code=1)

    def test_untrusted_fields_rejected_even_with_new_digest(self):
        self.revision()
        doc = json.loads(self.profile.read_bytes())
        self.profile.write_text(json.dumps({**doc, "environment": {**doc["environment"],
                                                                   "LD_PRELOAD": "/wrong"}}))
        self.publish()
        self.invoke(*self.confirm, code=1)

    def test_pointer_lock_and_unsafe_files(self):
        self.revision()
        fd = os.open(self.pointer.parent, os.O_DIRECTORY | os.O_RDONLY)
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
            self.invoke(*self.confirm, code=1)
        finally:
            os.close(fd)
        self.helper.chmod(0o777)
        self.invoke(*self.confirm, code=1)
        self.helper.chmod(0o700)
        self.starter.rename(self.base / "old")
        self.starter.symlink_to(self.base / "old")
        self.invoke(*self.confirm, code=1)

    def test_recheck_after_status(self):
        self.revision()
        real = launch_windows.status

        def changed(*args):
            result = real(*args)
            self.pointer.write_bytes(self.pointer.read_bytes() + b"\n")
            return result

        with patch.object(launch_windows, "__file__", str(self.tool)), \
                patch.object(launch_windows, "status", side_effect=changed), \
                patch.object(os, "execve") as execute:
            args = argparse.Namespace(root=None, prefix=None, wine=None, launch=True, confirm_sha256=self.sha)
            with self.assertRaisesRegex(ValueError, "во время проверки"):
                launch_windows.execute(args, self.env)
            execute.assert_not_called()
            args.prefix, args.wine = self.prefix, self.wine
            with redirect_stderr(io.StringIO()) as err:
                launch_windows.execute(args, self.env, resume=True)
            self.assertIn("во время проверки", json.loads(err.getvalue())["error"])
            execute.assert_called_once_with(self.starter, [str(self.starter)],
                                            {**self.env, launch_windows.SKIP: "1"})


if __name__ == "__main__":
    unittest.main()
