#!/usr/bin/python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""8999533 installer contract. Only controlled native receivers run. No Windows code."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
BASE = "89995335426f05ab5e57416d82dfba1c853b2198"
DIST = "tools/lab/distribution/"
PROPOSAL = False
FIX_SHA = "070af9497c02908c68fc0e01be3a781f57be176e4ccba17ef708094df79193d7"
# This mock records run/argv/environment and never invokes the PE argument.
PROTON = '''#!/usr/bin/python3 -IB
import os
import sys
assert len(sys.argv) == 3 and sys.argv[1] == "run"
assert "STEAM_COMPAT_DATA_PATH" in os.environ
for item in [*sys.argv, os.getcwd(), *(k+"="+v for k,v in os.environ.items())]:
    sys.stdout.buffer.write(os.fsencode(item)+b"\\0")
if sys.argv[2].endswith("/Отказ.exe"):
    sys.exit(38)
'''.encode()


def put(path, data, mode=0o600):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data)
    path.chmod(mode)


def pe():
    # PE32+ header without machine code, sections or entry point.
    raw = bytearray(328)
    raw[:2] = b"MZ"
    struct.pack_into("<I", raw, 60, 64)
    struct.pack_into("<4sHHIIIHHH", raw, 64, b"PE\0\0", 0x8664, 0, 0, 0, 0, 240, 0x22, 0x20b)
    return bytes(raw)


def prefix(path, version=None):
    (path / "drive_c/windows/system32").mkdir(parents=True)
    (path / "dosdevices").mkdir()
    (path / "dosdevices/c:").symlink_to("../drive_c")
    put(path / "system.reg", b"WINE REGISTRY Version 2\n#arch=win64\n")
    if version:
        put(path.parent / "version", version.encode())


def snapshot(root):
    return {str(p.relative_to(root)): p.readlink() if p.is_symlink() else
            (p.stat().st_mtime_ns, hashlib.sha256(p.read_bytes()).digest()) if p.is_file() else None
            for p in root.rglob("*")}


def fields(output):
    return [os.fsdecode(p) for p in output.split(b"\0")[:-1]]


class Installer(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        temp = tempfile.TemporaryDirectory()
        cls.addClassCleanup(temp.cleanup)
        stage = Path(temp.name)
        env = dict(PATH="/usr/bin:/bin", HOME=temp.name, TMPDIR=temp.name, LC_ALL="C.UTF-8")
        # Run from this worktree. Only the pinned Git objects are used.
        def source(file):
            return subprocess.check_output(["/usr/bin/git", "show", BASE + ":" + file], env=env)

        for file in ("gtk2_ardour/lab_installer.cc", "gtk2_ardour/lab_installer.h",
                     "gtk2_ardour/lab_scan_windows.h", "libs/ardour/lab_plugin_policy.h",
                     "libs/ardour/lab_plugin_policy.cc", "libs/ardour/ardour/libardour_visibility.h"):
            put(stage / file.split("/", 1)[1].removeprefix("ardour/"), source(file))
        flags = subprocess.check_output(["/usr/bin/pkg-config", "--cflags", "--libs", "glib-2.0"],
                                        cwd=stage, env=env, text=True).split()
        cls.choices = stage / "choices"
        subprocess.run(["/usr/bin/g++", "-std=c++17", "-Wall", "-Wextra", "-Werror", "-I.",
                        HERE / "installer_fixture.cc", "lab_plugin_policy.cc", *flags, "-o", cls.choices],
                       env=env, cwd=stage, check=True, timeout=40)
        cls.elf = cls.choices.read_bytes()
        cls.helpers = {name: source(DIST + file + ".py") for name, file in (
            ("installer", "installer"), ("compat-check", "compat_check"), ("windows-vst", "windows_vst"))}
        if PROPOSAL:
            # Render into stdout only. Never edit any Git checkout.
            before = stage / "installer.py"
            put(before, cls.helpers["installer"])
            patch = (HERE / "installer.patch").read_bytes().split(b"\ndiff --git ", 1)[0]
            fixed = subprocess.check_output(
                ["/usr/bin/patch", "--batch", "--silent", "--fuzz=0", "--output=-", before],
                input=patch + b"\n", env=env, cwd=stage)
            if hashlib.sha256(fixed).hexdigest() != FIX_SHA:
                raise ValueError("unexpected proposed installer")
            cls.helpers["installer"] = fixed

    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.base = Path(temp.name)
        self.studio = self.base / "Студия 9"
        self.lib = self.studio / "lib/ardour9"
        for name, data in self.helpers.items():
            put(self.lib / ("dawlab-" + name), data, 0o700)
        self.home = self.base / "Новый профиль"
        self.data = self.home / "Папка данных"
        self.data.mkdir(parents=True)
        self.cfg = self.home / "Настройки"
        self.env = dict(PATH="/missing", HOME=str(self.home), LC_ALL="C.UTF-8",
                        XDG_DATA_HOME=str(self.home / "чужие данные"), XDG_CONFIG_HOME=str(self.cfg),
                        DAWLAB_WINDOWS_DATA_HOME=str(self.data), WINEPREFIX="/foreign", WINELOADER="/old",
                        WINESERVER="/old", WINEDLLPATH="/old", WINEDLLOVERRIDES="bad=n", WINEARCH="win32",
                        STEAM_COMPAT_DATA_PATH="/foreign", GTK_PATH="/old", LV2_PATH="/old",
                        ARDOUR_DLL_PATH=str(self.lib), PRIVATE_TEST="never", LD_LIBRARY_PATH="/foreign")
        self.exe = self.base / "Мой набор" / "Синт 'A' ; $(ignored) & $HOME.ExE"
        put(self.exe, pe())
        self.wine = self.base / "Свой Wine 11/bin/wine"
        self.bundle = self.studio / "runtime/wine/bin/wine"
        for binary in (self.wine, self.bundle):
            put(binary, self.elf, 0o700)
            put(binary.with_name("wineserver"), self.elf, 0o700)
        self.pfx = self.base / "Диктор № 1"
        prefix(self.pfx)
        self.proton = self.base / "Набор Proton Experimental/proton"
        put(self.proton, PROTON, 0o700)
        self.files = self.proton.parent / "files"
        self.build = self.proton.parent / "version"
        put(self.build, b"1795610945 experimental-11.0-20261123b-x86_64\n")
        for file in ("bin/wine", "bin/wineserver", "lib/wine/x86_64-unix/ntdll.so"):
            put(self.files / file, self.elf, 0o700)
        self.compat = self.base / "Мои профили/compatdata/123/pfx"
        prefix(self.compat, "11.0-100\n")
        bridge = self.studio / "runtime/yabridge"
        for name in ("vst2", "vst3", "chainloader-vst2", "chainloader-vst3"):
            put(bridge / f"libyabridge-{name}.so", self.elf)
        put(bridge / "yabridgectl", self.elf, 0o700)
        put(bridge / "yabridge-host.exe.so", self.elf)
        put(bridge / "yabridge-host.exe", b"#!/bin/false\n# WINELOADER\n", 0o700)

    def invoke(self, phase, wine="", pfx="", name="", key="", code=0):
        result = subprocess.run([self.choices, phase, self.lib, self.exe, wine, pfx, name, key],
                                env=self.env, cwd=self.base, capture_output=True, timeout=5, check=True)
        argv = fields(result.stdout)
        if phase == "cancel":
            self.assertEqual(argv, [])
            return
        helper = self.lib / ("dawlab-compat-check" if phase == "check" else "dawlab-installer")
        self.assertEqual(argv[:3], [str(helper), "--exe", str(self.exe)])
        proc = subprocess.run(argv, env=self.env, cwd=self.base, stdin=subprocess.DEVNULL,
                              capture_output=True, timeout=10)
        self.assertEqual(proc.returncode, code, (proc.stderr, proc.stdout[:400]))
        if phase == "check":
            return json.loads(proc.stdout)
        if code == 2:
            self.assertEqual(proc.stdout, b"")
            self.assertTrue(proc.stderr)
            return proc.stderr.decode()
        parts = fields(proc.stdout)
        count = 3 if parts[1] == "run" else 2
        self.assertEqual(parts[count], str(self.exe.parent))
        self.assertEqual(parts[count - 1], str(self.exe))
        env = dict(item.split("=", 1) for item in parts[count+1:])
        self.assertEqual(env["XDG_DATA_HOME"], str(self.data))
        self.assertEqual(env["WINEDEBUG"], "-all")
        self.assertFalse(set(env) & {"LD_LIBRARY_PATH", "LV2_PATH", "GTK_PATH", "ARDOUR_DLL_PATH",
                                     "WINEARCH", "PRIVATE_TEST", "WINEDLLPATH", "WINEDLLOVERRIDES"})
        return parts[:count], env

    def launch(self, wine, pfx, key=""):
        args = ("", "", "", key) if key else (wine, pfx)
        before = snapshot(self.base)
        report = self.invoke("check", *args)
        self.assertTrue(report["ready"] and report["vst"]["ok"])
        self.assertEqual(before, snapshot(self.base))
        argv, env = self.invoke("accept", *args)
        self.assertEqual(before, snapshot(self.base))
        self.assertEqual(env["WINEPREFIX"], str(pfx))
        self.assertEqual(env["PATH"].split(":")[0], str(wine.parent))
        self.assertEqual({k: env[k] for k in report["installer"]["environment"]},
                         report["installer"]["environment"])
        if wine == self.proton:
            self.assertEqual(argv, [str(wine), "run", str(self.exe)])
            self.assertNotIn("WINELOADER", env)
            self.assertNotIn("WINESERVER", env)
            self.assertEqual(env["STEAM_COMPAT_DATA_PATH"], str(pfx.parent))
            self.assertEqual(env["STEAM_COMPAT_CLIENT_INSTALL_PATH"], str(self.home / ".steam/steam"))
            self.assertEqual(report["vst"]["environment"]["WINELOADER"], report["loader"])
        else:
            self.assertEqual(argv, [str(wine), str(self.exe)])
            self.assertEqual(env["WINESERVER"], str(wine.with_name("wineserver")))
            self.assertNotIn("STEAM_COMPAT_DATA_PATH", env)
        return report

    def test_wine_and_experimental(self):
        self.launch(self.wine, self.pfx)
        old = self.launch(self.proton, self.compat)
        self.assertEqual(old["prefix_version"], "11.0-100")
        self.assertEqual(old["loader"], str(self.files / "bin/wine"))
        # A complete replacement at the same path may change the Wine layout.
        put(self.build, b"1799999999 experimental-test-update\n")
        put(self.proton, PROTON + b"# update\n", 0o700)
        put(self.files / "bin/wine64", self.elf, 0o700)
        current = self.launch(self.proton, self.compat)
        self.assertEqual(current["loader"], str(self.files / "bin/wine64"))
        self.assertEqual(current["prefix_version"], old["prefix_version"])

    def test_policy_per_plugin(self):
        other = self.base / "Мои профили/compatdata/456/pfx"
        prefix(other, "11.0-100")
        policy = ("[Policy]\nversion=1\ngeneration=00acb062-c023-438e-834a-e791c5769222\n"
                  f"[Defaults]\nhost=Auto\nwine={self.wine}\nprefix={self.pfx}\ndxvk=false\nvkd3d=false\n"
                  f"[Plugin Windows_VST MTIz]\nwine={self.proton}\nprefix={self.compat}\n"
                  f"[Plugin Windows_VST NDU2]\nwine={self.proton}\nprefix={other}\n")
        put(self.cfg / "dawlab9/plugin-hosts.ini", policy.encode())
        self.launch(self.proton, self.compat, "123")
        self.launch(self.proton, other, "456")
        self.launch(self.wine, self.pfx, "789")

    def test_default_and_reuse(self):
        target = self.data / "dawlab9/windows/default/pfx"
        self.assertEqual(self.invoke("check")["code"], "prepare_default")
        self.assertFalse(target.exists())
        argv, env = self.invoke("accept")
        self.assertEqual(argv[0], str(self.bundle))
        self.assertEqual(env["WINEPREFIX"], str(target))
        before = snapshot(self.base)
        self.assertEqual(self.invoke("accept"), (argv, env))
        self.assertEqual(snapshot(self.base), before)

    def test_prepared_names(self):
        for name in ("Студия_1", "-Второй"):
            pfx = self.data / "dawlab9/windows/named" / name / "pfx"
            self.assertEqual(self.invoke("check", "", pfx, name)["code"], "prepare_named")
            self.assertFalse(pfx.exists())
            argv, env = self.invoke("accept", "", pfx, name)
            self.assertEqual(argv[0], str(self.bundle))
            self.assertEqual(env["WINEPREFIX"], str(pfx))
            self.assertTrue((pfx / ".dawlab-wine.json").is_file())
            self.invoke("accept", "", pfx, name, code=2)
            self.launch(self.bundle, pfx)

    def test_cancel_failure_and_missing(self):
        self.invoke("cancel", self.proton, self.compat)
        self.exe = self.exe.with_name("Отказ.exe")
        put(self.exe, pe())
        self.invoke("accept", self.wine, self.pfx, code=37)
        self.invoke("accept", self.proton, self.compat, code=38)
        self.invoke("accept", self.wine, self.base / "нет", code=2)
        self.invoke("accept", self.proton, self.pfx, code=2)
        put(self.exe, b"invalid")
        self.invoke("accept", self.wine, self.pfx, code=2)

    def discrepancy(self, wine, pfx, reason):
        before = snapshot(self.base)
        report = self.invoke("check", wine, pfx, code=1)
        self.assertEqual(report["code"], reason)
        if PROPOSAL:
            self.assertEqual(self.invoke("accept", wine, pfx, code=2).strip(), report["message"])
        else:
            # Document a known gap on the exact historical commit.
            argv, _ = self.invoke("accept", wine, pfx)
            self.assertEqual(argv[0], str(wine))
            print("8999533: handler reached despite", reason)
        self.assertEqual(before, snapshot(self.base))

    def test_missing_checker(self):
        helper = self.lib / "dawlab-compat-check"
        old = helper.rename(self.lib / "saved")
        if PROPOSAL:
            self.invoke("accept", self.wine, self.pfx, code=2)
            helper.symlink_to(old)
            self.invoke("accept", self.wine, self.pfx, code=2)
        else:
            self.invoke("accept", self.wine, self.pfx)

    def test_missing_wine_server(self):
        self.wine.with_name("wineserver").unlink()
        self.discrepancy(self.wine, self.pfx, "server")

    def test_win32(self):
        put(self.pfx / "system.reg", b"WINE REGISTRY Version 2\n#arch=win32\n")
        self.discrepancy(self.wine, self.pfx, "prefix_arch")

    def test_wrong_runtime_for_proton(self):
        self.discrepancy(self.wine, self.compat, "proton_prefix")

    def test_partial_experimental_update(self):
        self.assertTrue(self.invoke("check", self.proton, self.compat)["ready"])
        (self.files / "bin/wineserver").rename(self.files / "bin/old")
        self.discrepancy(self.proton, self.compat, "server")

    def test_wrong_c_drive(self):
        link = self.compat / "dosdevices/c:"
        link.unlink()
        link.symlink_to(self.pfx / "drive_c")
        self.discrepancy(self.proton, self.compat, "drive_c")

    def test_broken_version(self):
        put(self.compat.parent / "version", b"")
        self.discrepancy(self.proton, self.compat, "proton_version")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(add_help=False)
    cli.add_argument("--proposal", action="store_true")
    flags, rest = cli.parse_known_args()
    PROPOSAL = flags.proposal
    unittest.main(argv=[sys.argv[0], *rest])
