#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Synthetic byte fixtures and real helper APIs. No Steam tree, external tools or Wine processes."""
import argparse
import hashlib
import importlib.util
import json
from pathlib import Path
import struct
import sys
import tempfile
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location("proton_probe", Path(__file__).with_name("probe.py"))
probe = importlib.util.module_from_spec(spec)
spec.loader.exec_module(probe)
WORK = None


def elf(*, bits=64, soname=b"libc.so.6", tag=1, symbols=True):
    # Minimal program and section tables only. No machine code.
    data = bytearray(1024)
    magic = b"\x7fELF" + bytes([bits // 32, 1, 1])
    struct.pack_into("<16sHHIQQQIHHHHHH", data, 0, magic, 3, 62 if bits == 64 else 3,
                     1, 0, 64, 128, 0, 64, 56, 1, 64, 4, 0)
    names = b"\0" + soname + b"\0__wine_main\0__wine_spec_nt_header\0setpriority\0"
    data[400:400 + len(names)] = names
    for i, (kind, offset, length, link, stride) in enumerate(((3, 400, len(names), 0, 0),
                                                             (6, 512, 32, 1, 16),
                                                             (11, 576, 72, 1, 24)), 1):
        struct.pack_into("<IIQQQQIIQQ", data, 128 + i * 64, 0, kind, 0, 0, offset, length, link, 0, 1, stride)
    struct.pack_into("<qQ", data, 512, tag, 1)
    if symbols:
        for i, name in enumerate((b"__wine_main", b"__wine_spec_nt_header", b"setpriority")):
            struct.pack_into("<IBBHQQ", data, 576 + i * 24, names.index(name), 16, 0, int(i != 2), 0, 0)
    return bytes(data) + b"dlopen_dll\0wine-11.0\0"


def pe():
    data = bytearray(128)
    data[:2] = b"MZ"
    struct.pack_into("<I", data, 60, 64)
    data[64:70] = b"PE\0\0\x64\x86"
    struct.pack_into("<HH", data, 86, 0x2000, 0x20b)
    return bytes(data)


def put(path, raw):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(raw)
    path.chmod(0o755)
    return hashlib.sha256(raw).hexdigest()


def fixture(root, split):
    profile = "100 split" if split else "101 single"
    items = {"version": profile.encode(), "proton": b'#!synthetic\nSTEAM_COMPAT_DATA_PATH\nCURRENT_PREFIX_VERSION="test"\n',
             "files/bin/wine": elf(bits=32 if split else 64), "files/bin/wineserver": elf(),
             probe.NTDLL: elf(), probe.DLL: pe()}
    if split:
        items["files/bin/wine64"] = elf()
    return {profile: {"prefix_version": "test", "files": {k: put(root / k, v) for k, v in items.items()}}}


def studio_fixture(root):
    for script in ("compat_check.py", "windows_vst.py"):
        name = "dawlab-" + script.removesuffix(".py").replace("_", "-")
        put(root / "lib/ardour9" / name, (probe.HERE.parent / script).read_bytes())
    items = {f"libyabridge-{kind}.so": elf() for kind in
             ("vst2", "vst3", "clap", "chainloader-vst2", "chainloader-vst3", "chainloader-clap")}
    items.update({"yabridgectl": elf(), "yabridge-host.exe": b"#!synthetic\nWINELOADER",
                  "yabridge-host.exe.so": elf()})
    files = {"runtime/yabridge/" + name: {"sha256": put(root / "runtime/yabridge" / name, raw)}
             for name, raw in items.items()}
    return put(root / "share/dawlab/runtime.json", json.dumps({"files": files}).encode())


class TestProbe(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory(dir=WORK, prefix="synthetic-proton-")
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name).resolve()
        self.studio = self.root / "Studio"
        self.work = self.root / "Work"
        self.work.mkdir()
        self.one = self.root / "Single 64"
        self.two = self.root / "Split 32+64"
        self.records = fixture(self.one, False) | fixture(self.two, True)
        self.digest = studio_fixture(self.studio)
        (self.root / "libc.so.6").write_bytes(b"fixture")

    def inspect(self, *roots):
        with patch.object(probe, "profiles", return_value=self.records), \
             patch.object(probe, "RUNTIME", self.digest), \
             patch.object(probe, "HOST_DIRS", [self.root]), \
             patch("subprocess.Popen", side_effect=AssertionError("unexpected external program")):
            result = probe.probe(self.studio, [path / "proton" for path in roots], self.work)
        self.assertNotIn(str(self.root), json.dumps(result))
        self.assertFalse(result["executed"])
        self.assertFalse(list(self.work.iterdir()))
        return result

    def test_pins(self):
        self.assertEqual(len(probe.profiles()), 2)
        with self.assertRaisesRegex(probe.Issue, "unreviewed_launcher"):
            probe.read_distribution(self.one / "proton")

    def test_helpers_both_layouts(self):
        report = self.inspect(self.one, self.two)
        self.assertTrue(report["static_ok"], report)
        a, b = report["distributions"]
        self.assertEqual((a["wine_bits"], a["selected_loader"]), (64, "files/bin/wine"))
        self.assertEqual((b["wine_bits"], b["selected_loader"]), (32, "files/bin/wine64"))
        self.assertTrue(b["checks"]["flat_loader_rejects_32bit"])
        for row in (a, b):
            self.assertTrue(row["checks"]["flat_loader_rejects_proton_pfx"])
            self.assertEqual(row["checks"]["proton"]["installer"], "proton run")
            self.assertEqual(row["checks"]["proton"]["vst"], "direct-wine")
            self.assertIn("WINEDLLPATH", row["checks"]["proton"]["host_environment_keys"])
            self.assertNotIn("WINEDLLPATH", row["checks"]["flat_wine"]["host_environment_keys"])

    def test_architecture_and_dynamic_table(self):
        info = probe.elf64(elf())
        self.assertEqual(info["needed"], ["libc.so.6"])
        self.assertEqual(info["imports"], ["setpriority"])
        for raw in (b"MZ", elf(bits=32), elf()[:128], elf(soname=b"../lib.so"), elf(tag=15), elf(tag=29)):
            with self.assertRaises(probe.Issue):
                probe.elf64(raw)

    def test_protected_paths(self):
        for path in (Path("relative/proton"), self.root / "../proton", self.root / "userdata/proton",
                     self.root / "compatdata/proton", self.root / "pfx/proton"):
            with self.assertRaisesRegex(probe.Issue, "invalid_path"):
                probe.physical(path)
        with self.assertRaisesRegex(probe.Issue, "invalid_path"):
            probe.physical(self.root / "Steam", work=True)
        with self.assertRaisesRegex(probe.Issue, "scratch_inside_input"):
            probe.probe(self.studio, [self.one / "proton"], self.one)
        with self.assertRaises(probe.Issue):
            self.inspect(self.one, self.one)
        with self.assertRaises(probe.Issue):
            self.inspect()

    def test_links_shadow_and_permissions(self):
        (self.one / "files/bin/wine64").symlink_to(self.two / "files/bin/wine64")
        self.assertEqual(self.inspect(self.one)["distributions"][0]["error"], "shadow_loader_or_library")
        (self.two / "proton").chmod(0o644)
        self.assertEqual(self.inspect(self.two)["distributions"][0]["error"], "unsafe_mode")
        alias = self.root / "alias"
        alias.symlink_to(self.one)
        self.assertEqual(self.inspect(alias)["distributions"][0]["error"], "symlink")

    def test_no_dist_fallback_or_mixed_images(self):
        (self.one / "files").rename(self.one / "dist")
        (self.two / "files/bin/wineserver").write_bytes(elf(bits=32))
        a, b = self.inspect(self.one, self.two)["distributions"]
        self.assertEqual(a["error"], "invalid_or_missing_input")
        self.assertEqual(b["error"], "changed_hash")

    def test_missing_dependency(self):
        (self.root / "libc.so.6").rename(self.root / "absent")
        row = self.inspect(self.one)["distributions"][0]
        self.assertFalse(row["static_ok"])
        self.assertEqual(row["missing_host_filenames"], ["libc.so.6"])

    def test_installed_helper_is_never_imported(self):
        put(self.studio / "lib/ardour9/dawlab-compat-check", b"raise AssertionError()")
        report = self.inspect(self.one)
        self.assertFalse(report["static_ok"])
        self.assertFalse(report["helpers"]["compat_check.py"]["installed_matches"])

    def test_malformed_prefix(self):
        bad = probe.synthetic(self.work, "test", "win32")
        diag, status, _ = probe.selection(self.studio, self.one / "proton", bad, self.work / "home")
        self.assertFalse(diag["ok"] or status["static_ok"])
        self.assertEqual(diag["code"], "prefix_arch")

    def test_winelib_or_pe_mismatch(self):
        # Even with an updated synthetic pin the independent structure check must fail.
        self.records["101 single"]["files"][probe.DLL] = put(self.one / probe.DLL, b"not a PE")
        self.records["100 split"]["files"][probe.NTDLL] = put(self.two / probe.NTDLL, elf(symbols=False))
        a, b = self.inspect(self.one, self.two)["distributions"]
        self.assertFalse(a["static_ok"])
        self.assertEqual(b["error"], "unix_ntdll")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(add_help=False)
    cli.add_argument("--work", type=Path)
    options, rest = cli.parse_known_args()
    WORK = options.work
    unittest.main(argv=[sys.argv[0], *rest])
