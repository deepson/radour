#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Synthetic packaging tests. No installed Wine, display, prefix or network."""
import contextlib
import hashlib
import io
import json
from pathlib import Path
import struct
import subprocess
import sys
import tarfile
import tempfile
import unittest
from unittest.mock import patch

import bundle_wine as bundle


def make_file(path, data, executable=False):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data)
    path.chmod(0o755 if executable else 0o644)


def pe(bits=64, builtin=False):
    # Only for structural tests. Not executable code.
    data = bytearray(512)
    data[:2] = b"MZ"
    struct.pack_into("<I", data, 60, 128)
    if builtin:
        data[64:80] = b"Wine builtin DLL"
    struct.pack_into("<4sH", data, 128, b"PE\0\0", 0x8664 if bits == 64 else 0x14c)
    struct.pack_into("<H", data, 134, 1)
    struct.pack_into("<HHH", data, 148, 224, 0x2000, 0x20b if bits == 64 else 0x10b)
    struct.pack_into("<II", data, 128 + 24 + 224 + 16, 32, 480)
    return bytes(data)


def archive(path, files):
    with tarfile.open(path, "w:gz") as tar:
        for name, data in files.items():
            entry = tarfile.TarInfo(name)
            entry.size = len(data)
            tar.addfile(entry, io.BytesIO(data))


class BundleTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / "fixture.so"
            subprocess.run(["cc", "-shared", "-nostdlib", "-fPIC", "-x", "c", "-", "-o", path],
                           input=b"int test_fixture;", check=True, cwd=temp,
                           env=dict(bundle.ENV, HOME=temp, TMPDIR=temp))
            cls.elf = path.read_bytes()

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.work = Path(tmp.name)
        self.inputs = self.work / "inputs"
        self.out = self.work / "first bundle"
        self.args = []
        self.sources = []
        for name in bundle.PACKAGES:
            base = self.inputs / name
            make_file(base / "VERSION", b"1.2.3\n")
            make_file(base / "LICENSE", b"Synthetic fixture license")
            src = self.work / f"{name}-1.2.3.tar.gz"
            archive(src, {name + "/fixture.c": b"int test_fixture;"})
            self.args.extend(["--" + name, str(base)])
            self.sources.extend(["--source", f"{name}={src}"])
        self.wine = self.inputs / "wine"
        for leaf in ("wine", "wineserver"):
            make_file(self.wine / "bin" / leaf, self.elf, True)
        (self.wine / "bin/winecfg").symlink_to("wine")
        for leaf in ("ntdll.so", "win32u.so", "winevulkan.so", "winex11.so"):
            make_file(self.wine / "lib/wine/x86_64-unix" / leaf, self.elf)
        make_file(self.wine / "lib/wine/x86_64-windows/winex11.drv", pe(builtin=True))
        for file in ("ntdll.dll", "kernel32.dll", "kernelbase.dll", "user32.dll", "wineboot.exe", "winevulkan.dll"):
            make_file(self.wine / "lib/wine/x86_64-windows" / file, pe(builtin=True))
        for file in ("wine.inf", "nls/c_1252.nls"):
            make_file(self.wine / "share/wine" / file, b"fixture")
        self.yab = self.inputs / "yabridge"
        make_file(self.yab / "yabridge-host.exe", b"#!/bin/sh\nexit 99\n", True)
        for file in ("yabridge-host.exe.so", "libyabridge-vst2.so", "libyabridge-vst3.so"):
            make_file(self.yab / file, self.elf)
        for leaf in ("dxgi.dll", "d3d9.dll", "d3d10core.dll", "d3d11.dll"):
            make_file(self.inputs / "dxvk/x64" / leaf, pe())
        for leaf in ("d3d12.dll", "d3d12core.dll"):
            make_file(self.inputs / "vkd3d-proton/x64" / leaf, pe())

    def invoke(self, *args, missing=None):
        output = io.StringIO()
        # The synthetic host need not have Vulkan installed.
        with patch.object(sys, "argv", ["bundle_wine.py", "--no-system", *map(str, args)]), \
             patch.object(bundle, "dependencies", return_value=missing or ([], [])), \
             contextlib.redirect_stdout(output):
            bundle.main()
        return json.loads(output.getvalue())

    def build(self, *extra, **kwargs):
        return self.invoke("--out", self.out, *self.args, *self.sources, *extra, **kwargs)

    def test_strict_relocation_and_stability(self):
        self.assertTrue(self.build()["complete"])
        moved = self.out.rename(self.work / "moved")
        manifest = (moved / bundle.MANIFEST).read_bytes()
        self.assertNotIn(str(self.work).encode(), manifest)
        self.assertFalse(any(p.is_symlink() for p in moved.rglob("*")))
        self.assertTrue(self.invoke("--verify", moved)["complete"])
        self.build()
        self.assertEqual(manifest, (self.out / bundle.MANIFEST).read_bytes())
        for rel, item in json.loads(manifest)["files"].items():
            self.assertEqual(item["sha256"], hashlib.sha256((moved / rel).read_bytes()).hexdigest())

    def test_missing_and_no_overwrite(self):
        args = ["--out", self.out, *self.args[:-2], *self.sources[:-2]]
        with self.assertRaisesRegex(ValueError, "vkd3d-proton"):
            self.invoke(*args)
        self.assertFalse(self.out.exists())
        report = self.invoke(*args, "--allow-partial")
        self.assertEqual(report["missing"], ["vkd3d-proton"])
        self.assertFalse((self.out / "runtime/vkd3d-proton").exists())
        with self.assertRaisesRegex(ValueError, "incomplete"):
            self.invoke("--verify", self.out)
        self.assertEqual(report, self.invoke("--verify", self.out, "--allow-partial"))
        with self.assertRaisesRegex(ValueError, "already exists"):
            self.build()
        self.assertEqual(report, self.invoke("--verify", self.out, "--allow-partial"))

    def test_license_source_and_host_requirements(self):
        (self.yab / "LICENSE").rename(self.yab / "NOTICE")
        missing = (["missing.so.1"], ["GLIBC_999.0"])
        with self.assertRaisesRegex(ValueError, "yabridge:license"):
            self.invoke("--out", self.out, *self.args, missing=missing)
        status = self.invoke("--out", self.out, *self.args, "--allow-partial", missing=missing)
        self.assertEqual(status["missing_host_abi"], missing[1])
        self.assertEqual(status["missing_host_libraries"], missing[0])
        self.assertIn("wine:source", status["missing_materials"])
        self.assertFalse(status["complete"])

    def test_sha_mode_extra_file_and_manifest(self):
        self.build()
        exe = self.out / "runtime/wine/bin/wine"
        data = exe.read_bytes()
        exe.write_bytes(data[:-1] + bytes([data[-1] ^ 1]))
        with self.assertRaisesRegex(ValueError, "inventory"):
            self.invoke("--verify", self.out, "--allow-partial")
        exe.write_bytes(data)
        exe.chmod(0o644)
        with self.assertRaisesRegex(ValueError, "inventory"):
            self.invoke("--verify", self.out)
        exe.chmod(0o755)
        extra = self.out / "runtime/wine/bin/extra"
        extra.write_bytes(b"extra")
        with self.assertRaisesRegex(ValueError, "inventory"):
            self.invoke("--verify", self.out)
        extra.unlink()
        (self.out / bundle.MANIFEST).write_text("{}")
        with self.assertRaisesRegex(ValueError, "SHA-256"):
            self.invoke("--verify", self.out)

    def test_builtin_wrong_cpu_and_missing_host(self):
        dll = self.inputs / "vkd3d-proton/x64/d3d12.dll"
        for data, error in ((pe(builtin=True), "builtin"), (pe(32), "PE64"), (pe()[:-1], "truncated")):
            dll.write_bytes(data)
            with self.assertRaisesRegex(ValueError, error):
                self.build("--allow-partial")
            self.assertFalse(self.out.exists())
        dll.write_bytes(pe())
        (self.yab / "yabridge-host.exe.so").unlink()
        with self.assertRaisesRegex(ValueError, "required file"):
            self.build("--allow-partial")

    def test_source_and_driver(self):
        path = self.work / "wine-1.2.3.tar.gz"
        archive(path, {"program.dll": pe()})
        with self.assertRaisesRegex(ValueError, "no source code"):
            self.build()
        archive(path, {"fixture.cpp": b"int x;"})
        (self.wine / "lib/wine/x86_64-unix/winex11.so").unlink()
        with self.assertRaisesRegex(ValueError, "no paired"):
            self.build("--allow-partial")

    def test_host_detection(self):
        missing = bundle.dependencies({"wine": {"host_sonames": ["libdawlab_test_missing.so.1"],
                                                "abi_versions": ["GLIBC_999.0"]}})
        self.assertEqual(missing, (["libdawlab_test_missing.so.1"], ["GLIBC_999.0"]))

    def test_external_link_and_conflicting_versions(self):
        with self.assertRaisesRegex(ValueError, "conflicting versions"):
            self.build("--version", "wine=9.9")
        (self.wine / "bin/winedbg").symlink_to(self.yab / "LICENSE")
        with self.assertRaisesRegex(ValueError, "unsafe link"):
            self.build()
        self.assertFalse(self.out.exists())

    def test_cached_package_and_traversal(self):
        cache = self.work / "cache"
        cache.mkdir()
        path = cache / "dxvk-bin-1.2.3-1-x86_64.pkg.tar.gz"
        files = {".PKGINFO": b"pkgname = dxvk-bin\npkgver = 1.2.3-1\narch = x86_64\nlicense = Zlib\n"}
        for dll in (self.inputs / "dxvk/x64").iterdir():
            files["usr/share/dxvk/x64/" + dll.name] = dll.read_bytes()
        args = ["--cache-dir", cache, "--out", self.out, "--allow-partial"]
        archive(path, {**files, "../escape": b"bad"})
        with self.assertRaisesRegex(ValueError, "unsafe path"):
            self.invoke(*args)
        self.assertFalse((self.work / "escape").exists())
        archive(path, files)
        self.invoke(*args)
        info = json.loads((self.out / bundle.MANIFEST).read_text())["components"]["dxvk"]
        self.assertEqual("1.2.3-1", info["version"])
        self.assertEqual(hashlib.sha256(path.read_bytes()).hexdigest(), info["archive_sha256"])


if __name__ == "__main__":
    unittest.main()
