#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Synthetic negative tests for Studio 62 source handling. No programs under review run."""
import io
import json
from pathlib import Path
import sys
import tarfile
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import cargo62
import editor62
import studio62
import verify62


class Studio62(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()

    def archive(self, name, kind=tarfile.REGTYPE):
        data = io.BytesIO()
        with tarfile.open(fileobj=data, mode="w:gz", pax_headers={"comment": "1" * 40}) as tar:
            info = tarfile.TarInfo(name)
            info.type = kind
            tar.addfile(info, io.BytesIO())
        return data.getvalue()

    def test_pax_commit_required(self):
        raw = self.archive("pkg/file")
        self.assertEqual(list(cargo62.members(raw, "pkg", "1" * 40)), [("file", b"")])
        with self.assertRaisesRegex(ValueError, "revision"):
            list(cargo62.members(raw, "pkg", "2" * 40))

    def test_no_archived_paths_or_links(self):
        for name, kind in (("else/file", tarfile.REGTYPE), ("pkg/../other", tarfile.REGTYPE),
                           ("pkg/unsafe", tarfile.SYMTYPE)):
            with self.assertRaises(ValueError):
                list(cargo62.members(self.archive(name, kind), "pkg"))

    def test_unverified_lockfile(self):
        raw = self.archive("pkg/Cargo.lock")
        target = self.root / "source.tar.gz"
        target.write_bytes(raw)
        with self.assertRaisesRegex(ValueError, "SHA-256"):
            cargo62.plan(target)

    def test_missing_package_graph(self):
        metadata = self.root / "metadata.json"
        metadata.write_text(json.dumps({"packages": [], "resolve": {"nodes": []}}))
        with self.assertRaisesRegex(ValueError, "resolution"):
            studio62.cargo_nodes(metadata)

    def test_isolated_compilation_scope(self):
        argv = editor62.command(self.root)
        self.assertIn("--net", argv[:argv.index("/usr/bin/bwrap")])
        self.assertIn("--clearenv", argv)
        self.assertIn("--deesser", argv)
        self.assertIn("/input/tools/lab/ui_peer/calf/build.py", argv)
        self.assertNotIn("--share-net", argv)
        self.assertEqual(argv.count("--bind"), 1)
        self.assertEqual(argv[argv.index("--bind") + 1], str(self.root / "out"))

    def test_wrong_calibration_archive(self):
        raw = self.archive("calf-0.90.9/file")
        with self.assertRaisesRegex(ValueError, "Incomplete"):
            editor62.deesser_resources(raw, {editor62.SRC + "deesser/manifest.ttl": b"data"})

    def test_editor_binary_and_mode_are_checked(self):
        peer = editor62.BUNDLE + "deesser-peer"
        verify62.write(self.root, peer, b"test")
        pins = {peer: verify62.sha(b"test")}
        with self.assertRaisesRegex(ValueError, "executable"):
            editor62.compare_files(self.root, pins)
        (self.root / peer).chmod(0o700)
        editor62.compare_files(self.root, pins)
        (self.root / peer).write_bytes(b"changed")
        with self.assertRaisesRegex(ValueError, "mismatch"):
            editor62.compare_files(self.root, pins)

    def test_damaged_and_extra_files(self):
        verify62.write(self.root, "tool", b"sample")
        inventory = verify62.inventory(self.root)
        verify62.write(self.root, "SHA256SUMS", inventory)
        pin = verify62.sha(inventory)
        verify62.verify(self.root, pin)
        verify62.write(self.root, "extra", b"extra")
        with self.assertRaisesRegex(ValueError, "mismatch"):
            verify62.verify(self.root, pin)
        (self.root / "SHA256SUMS").write_bytes(verify62.inventory(self.root))
        with self.assertRaisesRegex(ValueError, "SHA-256"):
            verify62.verify(self.root, pin)

    def test_reject_link_in_kit(self):
        (self.root / "link").symlink_to("missing")
        with self.assertRaises(ValueError):
            verify62.inventory(self.root)

    def test_existing_destination_untouched(self):
        with self.assertRaises(ValueError):
            studio62.prepare(*([self.root] * 7))
        self.assertEqual(list(self.root.iterdir()), [])


if __name__ == "__main__":
    unittest.main()
