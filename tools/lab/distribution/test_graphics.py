#!/usr/bin/python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Synthetic x64 graphics diagnostics. No Wine, code loading or GPU access."""
from contextlib import redirect_stdout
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
import graphics_check as g
import audit_graphics as audit


def pe():
    data = bytearray(512)
    data[:2] = b"MZ"
    struct.pack_into("<I", data, 60, 128)
    struct.pack_into("<4sHH12xHHH", data, 128, b"PE\0\0", 0x8664, 1, 240, 0x2000, 0x20b)
    return data


def write(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data)


def save(path, data):
    write(path, json.dumps(data).encode())


class Graphics(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        temp = tempfile.TemporaryDirectory()
        cls.addClassCleanup(temp.cleanup)
        directory = Path(temp.name)
        target = directory / "stub.so"
        symbols = ("vkEnumerateInstanceVersion", "vkGetInstanceProcAddr", "vkCreateInstance",
                   "vk_icdGetInstanceProcAddr")
        subprocess.run(["/usr/bin/cc", "-x", "c", "-shared", "-fPIC", "-nostdlib", "-o", target, "-"],
                       input="".join(f"void {sym}(void) {{}}\n" for sym in symbols), text=True, check=True,
                       env={"HOME": temp.name, "TMPDIR": temp.name, "PATH": "/usr/bin:/bin"})
        cls.elf = target.read_bytes()

    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name) / "Студия 56"
        self.lib = Path(temp.name) / "lib"
        self.icds = Path(temp.name) / "icd.d"
        self.loader = self.lib / "libvulkan.so.1"
        self.driver = self.lib / "libvendor.so"
        self.manifest = self.icds / "vendor.json"
        write(self.loader, self.elf)
        write(self.driver, self.elf)
        self.describe()
        for path in g.selected(True, True) + [g.UNIX + n for n in audit.BACKENDS]:
            write(self.root / path, pe() if path.endswith(".dll") else self.elf)

    def describe(self, **params):
        driver = dict(library_path=self.driver.name, api_version="1.3.7")
        driver.update(params)
        save(self.manifest, dict(file_format_version="1.0.1", ICD=driver))

    def check(self, environ=None, **options):
        return g.check(self.root, lib_dirs=[self.lib], icd_dirs=[self.icds],
                       environ=environ or {}, **options)

    def test_isolated_success_and_overrides(self):
        result = self.check(environ={"VK_DRIVER_FILES": "/private/file", "LD_LIBRARY_PATH": "/private/lib"})
        self.assertTrue(result["ok"])
        self.assertIsNone(result["ready"])
        self.assertEqual(result["render_access"], "unknown")
        self.assertEqual(result["overrides"], ["VK_DRIVER_FILES", "LD_LIBRARY_PATH"])
        self.assertNotIn("/private", json.dumps(result))
        self.assertEqual(result["drivers"][0]["code"], "candidate")

    def test_access_evidence(self):
        for state in ("denied", "absent"):
            result = self.check(render_access=state)
            self.assertFalse(result["ok"])
            self.assertEqual(result["code"], "gpu_" + state)
        self.assertIsNone(self.check(render_access="allowed")["ready"])

    def test_loader_missing_wrong_class_and_permissions(self):
        self.loader.unlink()
        self.assertEqual(self.check()["code"], "loader_missing")
        write(self.loader, self.elf[:4] + b"\x01" + self.elf[5:])
        self.assertEqual(self.check()["code"], "loader_arch")
        original = g.regular

        def denied(path, roots):
            if path in (self.loader, self.manifest):
                raise PermissionError()
            return original(path, roots)

        with patch.object(g, "regular", denied):
            report = self.check()
            self.assertEqual(report["code"], "loader_permission")
            self.assertEqual(report["drivers"][0]["code"], "permission")

    def test_driver_absent_invalid_and_too_old(self):
        self.manifest.unlink()
        self.assertEqual(self.check()["code"], "no_driver")
        for value in (b"{", b"[]", b"\xff", b" " * 65537):
            write(self.manifest, value)
            self.assertEqual(self.check()["drivers"][0]["code"], "invalid")
        for expected, params in (("arch", dict(library_arch="32")), ("api", dict(api_version="1.2.999")),
                                 ("missing", dict(library_path="libgone.so")), ("invalid", dict(api_version=None))):
            self.describe(**params)
            report = self.check()
            self.assertFalse(report["ok"])
            self.assertEqual(report["drivers"][0]["code"], expected)

    def test_multi_icd_and_wrong_machine(self):
        write(self.driver, self.elf[:18] + b"\xb7\0" + self.elf[20:])
        self.assertEqual(self.check()["drivers"][0]["code"], "arch")
        self.manifest.rename(self.icds / "broken.json")
        self.describe(library_path="../lib/libvulkan.so.1")
        result = self.check()
        self.assertTrue(result["ok"])
        self.assertEqual([r["code"] for r in result["drivers"]], ["arch", "candidate"])

    def test_absolute_alias_and_software(self):
        self.describe(library_path=str(self.driver))
        self.assertTrue(self.check()["ok"])
        self.driver.rename(self.lib / "libvulkan_lvp.so")
        self.driver.symlink_to("libvulkan_lvp.so")
        self.assertEqual(self.check()["drivers"][0]["code"], "software")

    def test_ignore_untrusted_paths_and_fifo(self):
        self.describe(library_path=str(self.root / g.UNIX / "ntdll.so"))
        self.assertEqual(self.check()["drivers"][0]["code"], "outside")
        self.describe()
        self.driver.unlink()
        self.driver.symlink_to(self.root / g.UNIX / "ntdll.so")
        self.assertEqual(self.check()["drivers"][0]["code"], "outside")
        self.driver.unlink()
        os.mkfifo(self.driver)
        self.assertEqual(self.check()["drivers"][0]["code"], "outside")

    def test_selected_stack_and_dxgi(self):
        (self.root / "runtime/dxvk/x64/d3d11.dll").unlink()
        self.assertEqual(self.check(dxvk=True)["code"], "bundle_missing")
        self.assertTrue(self.check(vkd3d=True)["ok"])
        dxgi = self.root / "runtime/dxvk/x64/dxgi.dll"
        dxgi.unlink()
        self.assertEqual(self.check(vkd3d=True)["code"], "bundle_missing")
        data = pe()
        data[64:80] = b"Wine builtin DLL"
        write(dxgi, data)
        self.assertEqual(self.check(vkd3d=True)["code"], "bundle_builtin")
        write(dxgi, b"MZ")
        self.assertEqual(self.check(vkd3d=True)["code"], "bundle_arch")

    def test_backends(self):
        (self.root / g.UNIX / "winewayland.so").unlink()
        self.assertTrue(self.check()["ok"])
        (self.root / g.UNIX / "winex11.so").unlink()
        self.assertEqual(self.check()["code"], "no_backend")

    def test_entry_points(self):
        found = audit.inspect_host(self.root, self.check(), [self.lib])
        self.assertEqual(found["native"]["loader"]["issues"], [])
        self.assertEqual(found["icds"][str(self.driver)]["issues"], [])
        for path in (self.loader, self.driver):
            write(path, self.elf.replace(b"vk", b"xx"))
        broken = audit.inspect_host(self.root, self.check(), [self.lib])
        self.assertTrue(broken["native"]["loader"]["issues"])
        self.assertTrue(broken["icds"][str(self.driver)]["issues"])

    def test_broken_icd_does_not_hide_usable_candidate(self):
        write(self.lib / "broken.so", self.elf[:struct.unpack_from("<Q", self.elf, 40)[0]])
        self.manifest.rename(self.icds / "good.json")
        self.describe(library_path="broken.so")
        report = self.check()
        self.assertEqual([d["code"] for d in report["drivers"]], ["candidate", "candidate"])
        results = audit.inspect_host(self.root, report, [self.lib])
        self.assertTrue(results["icds"][str(self.lib / "broken.so")]["issues"])
        self.assertEqual(results["icds"][str(self.driver)]["issues"], [])

    def test_cli_json_missing_root(self):
        stream = io.StringIO()
        with redirect_stdout(stream):
            status = g.main(["--root", str(self.root / "missing"), "--json"])
        self.assertEqual(status, 1)
        self.assertEqual(json.loads(stream.getvalue())["code"], "root")

    def test_provenance(self):
        components = {k: dict(package=k, version="2.7.1", upstream="local") for k in audit.COMPONENTS}
        sources = {k: dict(v, archive=None) for k, v in components.items()}
        archive = "share/dawlab/sources/test.tar.gz"
        write(self.root / archive, b"synthetic")
        sources["vkd3d-proton"]["archive"] = archive
        components["vkd3d-proton"].update(archive_sha256="aa", archive="asset")
        registry = audit.SHARE + "sources/SOURCES.json"
        save(self.root / registry, sources)
        dll = "runtime/vkd3d-proton/x64/d3d12.dll"
        provenance = dict(asset=dict(digest="sha256:aa", name="asset"), release=dict(tag_name="v2.7.1"),
                          source={"test.tar.gz": audit.bundle.digest(self.root / archive)},
                          x64={"d3d12.dll": audit.bundle.digest(self.root / dll)})
        save(self.root / audit.PROVENANCE, provenance)
        paths = (dll, archive, registry, audit.PROVENANCE)
        manifest = self.root / audit.SHARE / "runtime.json"

        def inventory():
            files = {f: dict(sha256=audit.bundle.digest(self.root / f)) for f in paths}
            save(manifest, dict(files=files, components=components, complete=False, missing_materials=["wine:source"]))
            write(manifest.with_suffix(".json.sha256"), (audit.bundle.digest(manifest) + "  runtime.json").encode())

        inventory()
        self.assertEqual(audit.audit_sources(self.root, [dll])["missing_materials"], ["wine:source"])
        write(self.root / archive, b"modified")
        with self.assertRaisesRegex(ValueError, "checksum"):
            audit.audit_sources(self.root, [dll])
        inventory()
        with self.assertRaisesRegex(ValueError, "vkd3d source"):
            audit.audit_sources(self.root, [dll])


if __name__ == "__main__":
    unittest.main()
