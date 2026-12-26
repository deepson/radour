#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Synthetic tests for offline source correspondence, no package tools invoked."""
import gzip
import hashlib
import io
from pathlib import Path
import sys
import tarfile
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from source_review import extend, receipts


def tar_header(path, kind, size=0):
    entry = tarfile.TarInfo(path)
    entry.type = kind
    entry.size = size
    raw = bytearray(entry.tobuf(format=tarfile.USTAR_FORMAT))
    raw[148:156] = b"%07o\0" % int(raw[148:154], 8)
    return bytes(raw)


class Extension(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.archive = self.root / "sample.tar.gz"

    def test_archive_sha512(self):
        revision = "a" * 40
        comment = ("52 comment=" + revision + "\n").encode()
        global_record = tar_header("pax_global_header", b"g", len(comment)) + comment.ljust(512, b"\0")
        folder = tar_header("pkg/", b"5")
        body = b"abc".ljust(512, b"\0")
        prefixed = global_record + folder + tar_header("pkg/src/abc", b"0", 3) + body
        expected = global_record + tar_header("src/abc", b"0", 3) + body
        self.archive.write_bytes(gzip.compress(prefixed.ljust(10240, b"\0")))
        result = receipts.git_archive_sha512(self.archive)
        self.assertEqual(result, (hashlib.sha512(expected.ljust(10240, b"\0")).hexdigest(), revision))
        self.archive.write_bytes(gzip.compress(prefixed + bytes(512)))
        with self.assertRaises(ValueError):
            receipts.git_archive_sha512(self.archive)

    def test_prefix_and_header_checks(self):
        name = "src/" + "a" * 96
        self.assertEqual(receipts.stripped_header(tar_header("release/" + name, b"0"), b"release/"),
                         tar_header(name, b"0"))
        for path, kind in (("else/file", b"0"), ("release/../file", b"0"), ("release/file", b"2")):
            with self.assertRaises(ValueError):
                receipts.stripped_header(tar_header(path, kind), b"release/")

    def test_wrong_pax_revision_and_nested_submodule(self):
        commit = "b" * 40
        with tarfile.open(self.archive, "w:gz", pax_headers={"comment": commit}) as tar:
            folder = tarfile.TarInfo("repo/")
            folder.type = tarfile.DIRTYPE
            tar.addfile(folder)
            entry = tarfile.TarInfo("repo/.gitmodules")
            entry.size = 3
            tar.addfile(entry, io.BytesIO(b"abc"))
        with self.assertRaisesRegex(ValueError, "revision"):
            extend.files_and_revisions(self.archive, "c" * 40)
        with self.assertRaisesRegex(ValueError, "Nested"):
            extend.files_and_revisions(self.archive, commit, nested=True)

    def test_recipes_are_literal_only(self):
        good = "1" * 128
        self.assertEqual(receipts.checksums("\nsha512sums=('" + good + "')", "sha512sums"), [good])
        for expr in ("'SKIP'", "$pkgver", "'$(echo bad)'"):
            with self.assertRaises(ValueError):
                receipts.checksums("\nsha512sums=(" + expr + ")", "sha512sums")

    def test_reject_ambiguous_distribution_identity(self):
        with self.assertRaisesRegex(ValueError, "ambiguous"):
            receipts.field("Source: a\nSource: b", "Source", ": ")
        with self.assertRaises(ValueError):
            receipts.ar_members(b"!<arch>\nshort")

    def test_previous_kit_never_overwritten(self):
        with self.assertRaises(ValueError):
            extend.prepare(*([self.root] * 6))
        self.assertEqual(list(self.root.iterdir()), [])

    def test_input_scope(self):
        pins = extend.read_pins()
        self.assertEqual({k: len(v) for k, v in pins.items()},
                         {"arch": 3, "headers": 4, "debian": 1, "publications": 27})
        sources = set(pins["headers"]) | set(pins["publications"])
        self.assertFalse(any(name.endswith((".deb", ".dll", ".exe", ".zst")) for name in sources))


if __name__ == "__main__":
    unittest.main()
