#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Offline postinstall tests. All helper calls are intercepted in Python."""
import contextlib
import fcntl
import io
import json
import os
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import scan_windows as scan


def put(path, data=b"inert fixture", mode=0o600):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data)
    path.chmod(mode)


def snapshot(base):
    return {str(p.relative_to(base)): os.readlink(p) if p.is_symlink()
            else p.read_bytes() if p.is_file() else None for p in base.rglob("*")}


def wrap(profile, kind, target, binary=b"wrapper"):
    folder = profile / "home" / (".vst" if kind == "vst2" else ".vst3") / "yabridge"
    if kind == "vst2":
        wrapper = folder / (target.stem + ".so")
        link = wrapper.with_suffix(".dll")
    else:
        bundle = folder / (target.stem + ".vst3") / "Contents"
        wrapper = bundle / "x86_64-linux" / (target.stem + ".so")
        link = bundle / "x86_64-win" / (target.stem + ".vst3")
    put(wrapper, binary)
    link.parent.mkdir(parents=True, exist_ok=True)
    link.symlink_to(target)
    return str(folder)


class PostInstall(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.base = Path(temp.name).resolve()
        self.home = self.base / "untouched"
        self.data = self.base / "данные $HOME ; $(echo x)"
        self.root = self.base / "Studio 'test'"
        self.prefix = self.data / "dawlab9/windows/default/pfx"
        self.helper = self.root / "lib/ardour9/dawlab-windows-vst"
        self.wine = self.root / "runtime/wine/bin/wine"
        put(self.helper, mode=0o700)
        put(self.wine)
        for sub in (".vst/own.so", ".vst3/own.vst3", ".config/yabridgectl/config.toml"):
            put(self.home / sub)
        self.original = snapshot(self.home)
        self.env = {"HOME": str(self.home), "XDG_DATA_HOME": str(self.data), "PATH": "/untrusted",
                    "WINEPREFIX": "/unrelated", "LD_PRELOAD": "/wrong", "DISPLAY": ":123"}
        self.enterContext(patch.dict(os.environ, self.env, clear=True))
        self.run = self.enterContext(patch.object(subprocess, "run", side_effect=self.fake))
        self.enterContext(patch.object(subprocess, "Popen", side_effect=AssertionError("unexpected process")))

    def tearDown(self):
        self.assertEqual(self.original, snapshot(self.home))
        self.assertEqual(self.env, dict(os.environ))

    def invoke(self, *args, ok=True):
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            code = scan.main(["--root", str(self.root), *map(str, args)])
        data = json.loads(out.getvalue())
        self.assertEqual(code, 0 if ok else 1, data)
        self.assertEqual(data["ok"], ok)
        if not ok:
            self.assertFalse(data["activated"])
            self.assertTrue(data["error"])
        return data

    def fake(self, cmd, **kwargs):
        self.assertEqual(cmd[:4], [str(self.helper), "sync", "--root", str(self.root)])
        self.assertEqual(kwargs["cwd"], self.root)
        self.assertEqual(kwargs["env"], {"PATH": "/usr/bin:/bin", "LC_ALL": "C.UTF-8"})
        self.assertEqual(kwargs["stdin"], subprocess.DEVNULL)
        self.assertFalse(kwargs.get("shell"))
        self.assertGreater(kwargs["timeout"], 0)
        prefix = cmd[cmd.index("--prefix") + 1]
        profile = Path(cmd[cmd.index("--profile") + 1])
        self.assertFalse(os.path.lexists(profile))
        self.assertFalse(profile.is_relative_to(Path(prefix)))
        self.assertTrue(profile.is_relative_to(self.data))
        wine = cmd[cmd.index("--wine") + 1] if "--wine" in cmd else str(self.wine)
        info = {"profile": str(profile), "root": str(self.root), "targets": [], "scan": {},
                "environment": {"WINEPREFIX": prefix, "WINELOADER": wine}}
        if Path(wine).name == "proton":
            info["proton"] = {"script": wine}
            info["environment"]["WINELOADER"] = "/fake/Proton/files/bin/wine64"
        for flag, path in zip(cmd[2::2], cmd[3::2], strict=True):
            if flag not in ("--vst2", "--vst3"):
                continue
            kind = flag[2:]
            for plugin in Path(path).rglob("*"):
                if plugin.is_file() and plugin.suffix.lower() in (".dll", ".vst3"):
                    info["targets"].append(str(plugin))
                    info["scan"][kind] = wrap(profile, kind, plugin)
        info["plugins"] = len(info["targets"])
        payload = json.dumps(info).encode()
        put(profile / "profile.json", payload)
        return subprocess.CompletedProcess(cmd, 0, payload, b"")

    def plugins(self):
        tree = self.prefix / "drive_c/Program Files"
        self.vst2 = tree / "Steinberg/VSTPlugins"
        self.vst3 = tree / "Common Files/Vst3"
        self.dll = self.vst2 / "Vendor/Synth.DLL"
        self.bundle = self.vst3 / "Эхо.vst3/Contents/x86_64-win/Эхо.vst3"
        put(self.dll)
        put(self.bundle)
        put(tree / "Vstplugins/Keys.dll")
        put(tree / "Common Files/VST2/empty.txt")
        put(self.prefix / "drive_c/Program Files (x86)/VstPlugins/ignored.dll")
        put(self.prefix / "drive_c/windows/system32/ignored.dll")

    def test_preview_no_writes_or_processes(self):
        before = snapshot(self.base)
        self.assertEqual(self.invoke()["scan"], {})
        self.invoke("--sync", ok=False)
        self.assertEqual(before, snapshot(self.base))
        self.plugins()
        before = snapshot(self.base)
        result = self.invoke()
        self.assertTrue(result["dry_run"])
        self.assertEqual(result["prefix"], str(self.prefix))
        self.assertEqual(result["sources"]["vst2"], [str(self.vst2.parents[1] / "Vstplugins"), str(self.vst2)])
        self.assertEqual(result["sources"]["vst3"], [str(self.vst3)])
        self.assertEqual(result["candidates"], 3)
        self.assertEqual(before, snapshot(self.base))
        self.run.assert_not_called()

    def test_repeat_atomic_activation_reopen_and_argv(self):
        self.plugins()
        prior = snapshot(self.prefix)
        first = self.invoke("--sync")
        self.assertTrue(first["activated"])
        self.assertEqual(first["plugins"], 3)
        self.assertEqual(set(first["scan"]), {"vst2", "vst3"})
        self.assertEqual(self.run.call_args.args[0], [
            str(self.helper), "sync", "--root", str(self.root), "--prefix", str(self.prefix),
            "--profile", first["profile"], "--vst2", str(self.vst2.parents[1] / "Vstplugins"),
            "--vst2", str(self.vst2), "--vst3", str(self.vst3)])
        self.assertEqual(snapshot(self.prefix), prior)
        pointer = Path(first["active_file"])
        before = snapshot(Path(first["profile"]))
        old = pointer.read_bytes()
        replace = os.replace

        def check(tmp, dest):
            self.assertEqual(dest, pointer)
            self.assertEqual(tmp.parent, pointer.parent)
            self.assertEqual(pointer.read_bytes(), old)
            self.assertNotEqual(json.loads(tmp.read_bytes())["profile"], first["profile"])
            replace(tmp, dest)

        with patch.object(os, "replace", side_effect=check) as swap:
            second = self.invoke("--sync")
            swap.assert_called_once()
        self.assertNotEqual(second["profile"], first["profile"])
        self.assertEqual(before, snapshot(Path(first["profile"])))
        self.assertEqual(json.loads(pointer.read_bytes())["scan"], second["scan"])
        before = snapshot(self.base)
        self.assertEqual(self.invoke()["scan"], second["scan"])
        self.assertEqual(self.run.call_count, 2)
        self.assertEqual(snapshot(self.base), before)

    def test_separate_prefix_wine_and_proton(self):
        self.plugins()
        default = self.invoke("--sync")
        other = self.base / "отдельный ; prefix/pfx"
        put(other / "drive_c/Program Files/Common Files/VST2/Keys.dll")
        wine = self.base / "My Wine & $HOME/bin/wine"
        put(wine)
        args = ["--prefix", other, "--wine", wine]
        alt = self.invoke(*args, "--sync")
        self.assertEqual(set(alt["scan"]), {"vst2"})
        self.assertEqual(self.run.call_args.args[0][4:10],
                         ["--prefix", str(other), "--profile", alt["profile"], "--wine", str(wine)])
        put(self.base / "proton")
        proton = self.invoke("--prefix", other, "--wine", self.base / "proton", "--sync")
        self.assertEqual(len({d["active_file"] for d in (default, alt, proton)}), 3)
        self.assertEqual(self.invoke(*args)["profile"], alt["profile"])
        self.assertEqual(self.invoke()["profile"], default["profile"])

    def test_empty_xdg_fallback_and_invalid_paths(self):
        with patch.dict(os.environ, XDG_DATA_HOME=""):
            self.assertEqual(self.invoke()["prefix"], str(self.home / ".local/share/dawlab9/windows/default/pfx"))
        for bad in ("", "relative", "/a/../b", "/a:b", "//remote/file", "/odd\npath"):
            self.invoke("--prefix", bad, "--sync", ok=False)
            self.invoke("--wine", bad, "--sync", ok=False)
        for bad in (self.home / ".vst", self.prefix, self.root):
            with patch.dict(os.environ, XDG_DATA_HOME=str(bad)):
                self.invoke("--prefix", self.prefix, "--sync", ok=False)
        self.invoke("--syn", ok=False)
        self.run.assert_not_called()

    def test_reject_links_mixed_and_ambiguous_names(self):
        self.plugins()
        for link in (self.vst2 / "link", self.vst2.parents[1] / "VST2", self.data / "dawlab9/windows/scan"):
            link.symlink_to(self.home)
            self.invoke("--sync", ok=False)
            link.unlink()
        put(self.vst2 / "Wrong.vst3")
        self.invoke("--sync", ok=False)
        (self.vst2 / "Wrong.vst3").unlink()
        (self.vst2.parent / "vstplugins").mkdir()
        self.invoke("--sync", ok=False)
        self.run.assert_not_called()

    def test_helper_errors_bad_output_and_failed_publish_leave_old_pointer(self):
        self.plugins()
        first = self.invoke("--sync")
        pointer = Path(first["active_file"])
        before = pointer.read_bytes()
        prior = snapshot(Path(first["profile"]))
        for failure in (subprocess.TimeoutExpired("fake", 600), PermissionError("test"),
                        lambda *a, **k: subprocess.CompletedProcess([], 1, b"", b"failure"),
                        lambda *a, **k: subprocess.CompletedProcess([], 0, b"not-json", b""),
                        lambda *a, **k: subprocess.CompletedProcess([], 0, b"{}", b"")):
            self.run.side_effect = failure
            self.assertEqual(self.invoke("--sync", ok=False)["scan"], first["scan"])
            self.assertEqual(pointer.read_bytes(), before)
        self.run.side_effect = self.fake
        with patch.object(os, "replace", side_effect=OSError("test replace")):
            self.invoke("--sync", ok=False)
        self.assertEqual(pointer.read_bytes(), before)
        self.assertEqual(prior, snapshot(Path(first["profile"])))
        self.assertEqual([p for p in pointer.parent.iterdir() if p.is_file()], [pointer])

    def test_untrusted_or_changed_result_never_activated(self):
        self.plugins()
        pointer = Path(self.invoke()["active_file"])

        def corrupt(*args, **kwargs):
            proc = self.fake(*args, **kwargs)
            data = json.loads(proc.stdout)
            change(data)
            proc.stdout = json.dumps(data).encode()
            put(Path(data["profile"]) / "profile.json", proc.stdout)
            return proc

        self.run.side_effect = corrupt
        for change in (lambda r: r["scan"].update(vst3=str(self.home / ".vst3")),
                       lambda r: r["environment"].update(WINEPREFIX="/other"),
                       lambda r: r["environment"].update(WINELOADER="/wrong"),
                       lambda r: r.update(plugins=1, targets=r["targets"][:1]),
                       lambda r: r.update(root="/wrong"),
                       lambda r: put(self.vst2 / "changed.dll")):
            self.invoke("--sync", ok=False)
            self.assertFalse(pointer.exists())

    def test_stale_profile_and_vst3_only_recovery(self):
        self.plugins()
        first = self.invoke("--sync")
        marker = Path(first["profile"]) / "profile.json"
        marker.write_bytes(marker.read_bytes() + b"\n")
        self.assertEqual(self.invoke(ok=False)["scan"], {})
        second = self.invoke("--sync")
        next(Path(second["scan"]["vst3"]).rglob("*.so")).unlink()
        self.assertEqual(self.invoke(ok=False)["scan"], {})
        self.dll.unlink()
        (self.vst2.parents[1] / "Vstplugins/Keys.dll").unlink()
        third = self.invoke("--sync")
        self.assertEqual(set(third["scan"]), {"vst3"})
        self.assertNotIn("--vst2", self.run.call_args.args[0])
        self.bundle.unlink()
        self.assertEqual(self.invoke(ok=False)["scan"], {})
        self.invoke("--sync", ok=False)

    def test_concurrent_writer_and_pointer_symlink(self):
        self.plugins()
        pointer = Path(self.invoke("--sync")["active_file"])
        before = pointer.read_bytes()
        fd = os.open(pointer.parent, os.O_RDONLY | os.O_DIRECTORY)
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
            self.invoke("--sync", ok=False)
        finally:
            os.close(fd)
        self.assertEqual(pointer.read_bytes(), before)
        pointer.unlink()
        pointer.symlink_to(self.home / ".vst/own.so")
        self.invoke("--sync", ok=False)
        self.assertTrue(pointer.is_symlink())
        self.assertEqual(self.run.call_count, 1)

    def test_removal_during_failed_sync_invalidates_scan(self):
        self.plugins()
        first = self.invoke("--sync")
        pointer = Path(first["active_file"])
        before = pointer.read_bytes()

        def removed(*args, **kwargs):
            self.dll.unlink()
            return subprocess.CompletedProcess([], 1, b"", b"interrupted")

        self.run.side_effect = removed
        result = self.invoke("--sync", ok=False)
        self.assertEqual(result["scan"], {})
        self.assertTrue(result["previous_error"])
        self.assertEqual(pointer.read_bytes(), before)

    def test_installed_root_and_private_storage(self):
        self.plugins()
        out = io.StringIO()
        with patch.object(scan, "__file__", str(self.helper.with_name("dawlab-scan-windows"))), \
                contextlib.redirect_stdout(out):
            self.assertEqual(scan.main([]), 0)
        data = json.loads(out.getvalue())
        self.assertEqual(data["root"], str(self.root))
        directory = Path(data["active_file"]).parent
        directory.mkdir(parents=True)
        directory.chmod(0o755)
        self.invoke("--sync", ok=False)
        self.run.assert_not_called()

    def test_missing_unsafe_or_redirected_helper(self):
        self.plugins()
        for mode in (0o600, 0o777, 0o4700):
            self.helper.chmod(mode)
            self.invoke("--sync", ok=False)
        self.helper.unlink()
        self.invoke("--sync", ok=False)
        self.helper.symlink_to(self.wine)
        self.invoke("--sync", ok=False)
        self.run.assert_not_called()

    @unittest.skipUnless(Path(__file__).with_name("windows_vst.py").is_file(),
                         "Place windows_vst.py alongside this test for the helper contract")
    def test_windows_vst_contract_in_process(self):
        import windows_vst as helper

        # Minimal header bytes, no executable code. Simulate only the
        # controller and process boundary, using the actual helper parser,
        # prefix checks, sources, output verification and manifest writer.
        elf = bytearray(120)
        elf[:6] = b"\x7fELF\x02\x01"
        struct.pack_into("<HH", elf, 16, 3, 62)
        struct.pack_into("<Q", elf, 32, 64)
        struct.pack_into("<HHH", elf, 52, 64, 56, 1)
        pe = b"MZ" + bytes(58) + (64).to_bytes(4, "little") + b"PE\0\0\x64\x86" + bytes(16) + b"\0\x20\x0b\x02"
        self.plugins()
        for plugin in (self.dll, self.bundle, self.vst2.parents[1] / "Vstplugins/Keys.dll"):
            put(plugin, pe)
        (self.prefix / "drive_c/windows/system32").mkdir(exist_ok=True)
        (self.prefix / "dosdevices").mkdir()
        put(self.prefix / "system.reg", b"#arch=win64\n")
        bridge = self.root / "runtime/yabridge"
        for name in (*helper.LIBS, "yabridgectl", "yabridge-host.exe.so"):
            put(bridge / name, elf, 0o700)
        put(bridge / "yabridge-host.exe", b"#!mock WINELOADER", 0o700)
        put(self.wine, elf, 0o700)
        put(self.wine.with_name("wineserver"), elf, 0o700)
        before = snapshot(self.prefix)
        added = []

        def controller(argv, env, cwd):
            self.assertEqual(argv[0], bridge / "yabridgectl")
            self.assertEqual(Path(env["HOME"]), cwd / "home")
            self.assertNotIn("WINEPREFIX", env)
            if argv[1] == "add":
                config = cwd / "config/yabridgectl/config.toml"
                lines = [line for line in config.read_text().splitlines() if not line.startswith("plugin_dirs")]
                added.append(str(argv[2]))
                config.write_text("\n".join(lines + ["plugin_dirs = " + json.dumps(added)]))
            else:
                self.assertEqual(argv[1:], ["sync", "--no-verify"])
                for folder in added:
                    for plugin in Path(folder).rglob("*"):
                        if plugin.is_file():
                            wrap(cwd, scan.FORMATS[plugin.suffix.lower()], plugin, elf)
            return ""

        def boundary(cmd, **kwargs):
            self.assertEqual(cmd[0], str(self.helper))
            out, err = io.StringIO(), io.StringIO()
            with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
                code = helper.main(cmd[1:])
            return subprocess.CompletedProcess(cmd, code, out.getvalue().encode(), err.getvalue().encode())

        self.run.side_effect = boundary
        with patch.object(helper, "run", side_effect=controller):
            result = self.invoke("--sync")
            self.assertEqual(result["plugins"], 3)
            self.assertEqual(self.invoke()["scan"], result["scan"])
            self.assertEqual(snapshot(self.prefix), before)
            self.assertEqual(len(added), 3)


if __name__ == "__main__":
    unittest.main()
