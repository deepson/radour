# SPDX-License-Identifier: GPL-3.0-or-later
"""Test staging with inert bytes, never execute a Wine payload."""
import hashlib
from pathlib import Path
import tempfile
import unittest

import wine_kit as kit


class Staging(unittest.TestCase):
    def setUp(self):
        cache = tempfile.TemporaryDirectory()
        self.addCleanup(cache.cleanup)
        base = Path(cache.name)
        self.source = base / "old"
        self.dest = base / "dest"
        self.source.mkdir()
        self.manifest = self.source / "SHA256SUMS"
        self.name = "runtime/wine/bin/wine"
        self.loader = self.source / self.name
        self.loader.parent.mkdir(parents=True)
        self.loader.write_bytes(b"fixture")
        self.loader.chmod(0o755)
        self.pin = hashlib.sha256(b"fixture").hexdigest()
        self.manifest.write_text(f"{self.pin}  {self.name}\n")

    def test_selective(self):
        with self.manifest.open("a") as out:
            for path in ["runtime/yabridge/tool", "lib/ardour9/plugin", "profile/drive_c/file"]:
                out.write(f"{self.pin}  {path}\n")
        self.assertEqual(kit.copy_runtime(self.source, self.dest), 1)
        self.assertEqual((self.dest / self.name).read_bytes(), b"fixture")
        self.assertEqual((self.dest / self.name).stat().st_mode & 0o7777, 0o755)
        self.assertFalse((self.dest / "runtime/yabridge").exists())

    def test_receipt(self):
        kit.copy_runtime(self.source, self.dest)
        receipt = self.dest / kit.RECEIPT
        receipt.write_bytes(kit.inventory(self.dest))
        self.assertEqual(receipt.read_bytes(), self.manifest.read_bytes())
        kit.verify_receipt(self.dest)
        loader = self.dest / self.name
        loader.write_bytes(b"modified")
        with self.assertRaisesRegex(ValueError, "checksum"):
            kit.verify_receipt(self.dest)
        loader.unlink()
        with self.assertRaisesRegex(ValueError, "inventory"):
            kit.verify_receipt(self.dest)

    def test_receipt_rejects_extras(self):
        kit.copy_runtime(self.source, self.dest)
        (self.dest / kit.RECEIPT).write_bytes(kit.inventory(self.dest))
        extra = self.dest / "added.so"
        extra.write_bytes(b"extra")
        with self.assertRaisesRegex(ValueError, "inventory"):
            kit.verify_receipt(self.dest)
        extra.unlink()
        extra.symlink_to(self.loader)
        with self.assertRaisesRegex(ValueError, "symlink"):
            kit.verify_receipt(self.dest)

    def test_bad_checksum_not_published(self):
        self.loader.write_bytes(b"modified")
        with self.assertRaisesRegex(ValueError, "Checksum"):
            kit.stage(self.source, self.source, self.dest)
        self.assertEqual(list(self.dest.iterdir()), [])

    def test_traversal(self):
        self.manifest.write_text(f"{self.pin}  runtime/wine/../../../escaped\n")
        with self.assertRaisesRegex(ValueError, "manifest"):
            kit.copy_runtime(self.source, self.dest)

    def test_symlink(self):
        link = self.loader.with_name("other")
        link.symlink_to(self.loader)
        self.manifest.write_text(f"{self.pin}  runtime/wine/bin/other\n")
        with self.assertRaises(kit.wine.Problem):
            kit.copy_runtime(self.source, self.dest)

    def test_no_overwrite(self):
        (self.dest / kit.KIT).mkdir(parents=True)
        with self.assertRaisesRegex(ValueError, "already exists"):
            kit.stage(self.source, self.source, self.dest)


if __name__ == "__main__":
    unittest.main()
