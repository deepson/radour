#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Synthetic tests for the Studio 62 to 63 comparison."""
import json
from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import delta63 as d


class Delta(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        (self.root / "tool").write_bytes(b"test")
        (self.root / "alias").symlink_to("tool")
        sums = "".join(f"{d.v.sha(b'test')}  {key}\n" for key in ("alias", "tool")).encode()
        (self.root / "SHA256SUMS").write_bytes(sums)
        self.pin = d.v.sha(sums)
        self.shape = d.v.sha(json.dumps(d.shape(self.root), sort_keys=True, separators=(",", ":")).encode())

    def test_receipt_is_specific(self):
        row = f"{d.BEFORE}  {d.INSTALLER}\n".encode()
        self.assertEqual(d.replace_line(row), f"{d.AFTER}  {d.INSTALLER}\n".encode())
        for wrong in (row + row, b"", row.replace(b"dawlab-installer", b"else")):
            with self.assertRaises(ValueError):
                d.replace_line(wrong)

    def test_payload_modified(self):
        d.inspect(self.root, self.pin, self.shape)
        (self.root / "tool").write_bytes(b"changed")
        with self.assertRaisesRegex(ValueError, "content mismatch"):
            d.inspect(self.root, self.pin, self.shape)

    def test_link_retargeted(self):
        (self.root / "alias").unlink()
        (self.root / "alias").symlink_to("../tool")
        with self.assertRaisesRegex(ValueError, "targets changed"):
            d.inspect(self.root, self.pin, self.shape)

    def test_mode_changed(self):
        path = self.root / "tool"
        path.chmod(path.stat().st_mode ^ 0o100)
        with self.assertRaisesRegex(ValueError, "permissions"):
            d.inspect(self.root, self.pin, self.shape)

    def test_unlisted_directory(self):
        (self.root / "empty").mkdir()
        with self.assertRaisesRegex(ValueError, "Paths"):
            d.inspect(self.root, self.pin, self.shape)

    def test_preserve_original(self):
        with self.assertRaisesRegex(ValueError, "new private"):
            d.prepare(self.root, self.root, self.root, self.root)
        d.inspect(self.root, self.pin, self.shape)


if __name__ == "__main__":
    unittest.main()
