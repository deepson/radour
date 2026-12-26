#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Offline synthetic checks. All test files are temporary and no plugin is loaded."""
import io
import json
from pathlib import Path
import sys
import tarfile
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from source_review import prepare as review


class Review(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.studio = self.root / "Studio 61"
        self.studio.mkdir()
        self.out = self.root / "Исходники"
        self.out.mkdir(mode=0o700)

    def test_pinned_recipes(self):
        recipes = json.loads(review.checked(review.HERE / "recipes.json", review.RECIPES))
        for path, digest in recipes.items():
            self.assertEqual(review.sha(review.recipe(path, digest)), digest)
        self.assertIn("tools/lab/ui_peer/calf/build.py", recipes)
        self.assertIn("tools/lab/ui_peer/overlay.py", recipes)
        self.assertIn("gtk2_ardour/lv2_external_ui.h", recipes)

    def test_unpinned_git_recipe_rejected(self):
        with patch.object(review.subprocess, "run") as git:
            with self.assertRaisesRegex(ValueError, "reviewed set"):
                review.recipe("tools/lab/ui_peer/calf/build.py", "0" * 64)
            git.assert_not_called()

    def test_preserve_destination_and_studio(self):
        for out in (self.out, self.studio / "new"):
            with self.assertRaises(ValueError):
                review.prepare(self.studio, None, None, out)
        self.assertEqual(list(self.out.iterdir()), [])
        self.assertEqual(list(self.studio.iterdir()), [])

    def test_changed_studio_receipt(self):
        (self.studio / "SHA256SUMS").write_bytes(b"self-declared")
        with self.assertRaisesRegex(ValueError, "SHA-256"):
            review.prepare(self.studio, None, None, self.root / "new")
        self.assertFalse((self.root / "new").exists())

    def test_review_pins_cannot_be_resigned_locally(self):
        review.write(self.out, "source/A", b"reviewed")
        sums = review.inventory(self.out)
        review.write(self.out, "SHA256SUMS", sums)
        with patch.object(review, "KIT", review.sha(sums)):
            review.verify(self.out)
            review.write(self.out, "unreviewed", b"added")
            with self.assertRaisesRegex(ValueError, "inventory"):
                review.verify(self.out)
            (self.out / "SHA256SUMS").write_bytes(review.inventory(self.out))
            with self.assertRaisesRegex(ValueError, "SHA-256"):
                review.verify(self.out)

    def test_unsafe_input_types_and_paths(self):
        regular = self.root / "input.txt"
        regular.write_bytes(b"known")
        link = self.out / "link"
        link.symlink_to(regular)
        with self.assertRaises(ValueError):
            review.checked(link, review.sha(b"known"))
        with self.assertRaises(ValueError):
            review.inventory(self.out)
        with self.assertRaises(ValueError):
            review.write(self.out, "../escape", b"denied")
        self.assertFalse((self.root / "escape").exists())

    def test_file_permissions(self):
        review.write(self.out, "data", b"opaque")
        (self.out / "data").chmod(0o644)
        with self.assertRaisesRegex(ValueError, "permissions"):
            review.inventory(self.out)

    def test_calf_reject_unknown_entries(self):
        path = self.studio / "licenses/calf/recipe/source.tar.gz"
        path.parent.mkdir(parents=True)
        with tarfile.open(path, "w:gz") as archive:
            archive.addfile(tarfile.TarInfo("unexpected"), io.BytesIO())
        with self.assertRaisesRegex(ValueError, "Unexpected Calf"):
            review.calf_sources(self.studio, {"source_members": {}}, {})

    def test_eq10q_original_requires_proof(self):
        block = b"##LV2 GUI extension\neditor\n"
        marker = b"##LV2 plugin binary\n"
        ref = b"guiext:ui identifier\n"
        original = b"header\n" + block + marker + b"name\n" + ref + b"tail\n"
        upstream = original.replace(b"header", b"different-header")
        result = original.replace(block, b"").replace(ref, b"")
        self.assertEqual(review.original_ttl(result, upstream, review.sha(original)), original)
        with self.assertRaisesRegex(ValueError, "could not be verified"):
            review.original_ttl(result, upstream, review.sha(upstream))

    def test_partial_sources_do_not_publish(self):
        for name in ("wine", "dxvk", "lsp-plugins.lv2", "gtkmm", "sapistaEQv2.lv2"):
            self.assertTrue(review.GAPS[name])


if __name__ == "__main__":
    unittest.main()
