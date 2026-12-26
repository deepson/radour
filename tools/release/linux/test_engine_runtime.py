# SPDX-License-Identifier: GPL-3.0-or-later
"""Test staging with dummy files, without executing an ELF or Waf."""
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import engine_runtime as runtime


class InstalledEngine(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name).resolve()
        self.host = self.root / "kit/GPUI/host"
        self.links = self.host / "lib"
        self.links.mkdir(parents=True)
        self.lib = self.root / "build/libs"
        self.lib.mkdir(parents=True)

    def test_external_link_cannot_be_packaged(self):
        other = self.root / "private"
        other.write_bytes(b"untouched")
        (self.links / "libardour.so.3").symlink_to(other)
        with self.assertRaisesRegex(ValueError, "invalid Waf link"):
            runtime.stage(self.root, self.host)
        self.assertEqual(other.read_bytes(), b"untouched")
        self.assertFalse((self.host / "ardour").exists())

    def test_developer_links_survive_failed_staging(self):
        so = self.lib / "libardour.so"
        so.write_bytes(b"elf")
        link = self.links / "libardour.so.3"
        link.symlink_to(so)
        with self.assertRaisesRegex(ValueError, "system_config"):
            runtime.stage(self.root, self.host)
        self.assertTrue(link.samefile(so))
        self.assertEqual(list(self.host.iterdir()), [self.links])

    def test_real_files_cannot_be_replaced(self):
        data = self.links / "existing"
        data.write_bytes(b"saved")
        with self.assertRaisesRegex(ValueError, "invalid Waf link"):
            runtime.stage(self.root, self.host)
        self.assertEqual(data.read_bytes(), b"saved")

    @patch.object(runtime.subprocess, "check_output")
    def test_loader_paths(self, readelf):
        readelf.return_value = "(RPATH) Library rpath: [$ORIGIN/lib]\n(NEEDED) Shared library: [libtest.so.1]"
        self.assertEqual(list(runtime.dependencies("fixture")), ["libtest.so.1"])
        for entry in ("(RUNPATH) [/home/build]", "(RPATH) [$ORIGIN/lib:]", "(NEEDED) [../test.so]"):
            with self.subTest(entry=entry), self.assertRaises(ValueError):
                readelf.return_value = entry
                list(runtime.dependencies("fixture"))


if __name__ == "__main__":
    unittest.main()
