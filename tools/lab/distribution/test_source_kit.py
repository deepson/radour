#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Only synthetic packages, documents and pacman records. No host database access."""

import gzip
import json
from pathlib import Path
import tempfile
import unittest

from source_kit import DATA, GPL2, GPL3, LV2, build, digest


class SourceKitTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name) / "машина с пробелами"
        self.box = self.root / "box"
        self.out = self.root / "empty"
        self.db = self.root / "db"
        self.licenses = self.root / "licenses"
        for folder in (self.box, self.out, self.db, self.licenses):
            folder.mkdir(parents=True)
        self.runtime = {"schema": 1, "components": {}, "files": {}, "missing": ["not-shipped"]}
        self.sources = {}

    def put(self, name, data, root=None):
        path = (root or self.box) / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(data, encoding="utf-8")
        return path

    def add_package(self, name, license, hashes, version="1-1", base=None):
        folder = self.db / f"{name}-{version}"
        self.put("desc", f"%NAME%\n{name}\n\n%VERSION%\n{version}\n\n%BASE%\n{base or name}\n\n"
                 f"%LICENSE%\n{license}\n\n%PACKAGER%\nPRIVATE_BUILDER\n\n%URL%\nfile:///home/PRIVATE\n\n"
                 "%INSTALLDATE%\n1700000000\n\n%DEPENDS%\nHOST_ONLY\n", folder)
        self.put("files", "%FILES%\nusr/bin/unused\n", folder)
        with gzip.open(folder / "mtree", "wt") as stream:
            for i, sha in enumerate(hashes):
                stream.write(f"./usr/lib/test{i} sha256digest={sha}\n")
        return folder

    @staticmethod
    def record(path):
        return {"sha256": digest(path), "size": path.stat().st_size}

    def add_runtime(self, key, package, license, name="example"):
        meta = {"path": "runtime/" + key, "version": "1-1", "licenses": [license],
                "package": package, "upstream": "https://example.invalid/PRIVATE_BUILDER",
                "host_sonames": ["HOST_ONLY"]}
        self.runtime["components"][key] = meta
        local = "runtime/" + key + "/" + name
        path = self.put(local, key)
        self.runtime["files"][local] = self.record(path)
        self.sources[key] = {"package": package, "version": "1-1", "archive": None}
        return self.add_package(package, license, [digest(path)])

    def seal(self):
        if self.runtime["components"]:
            self.put(DATA + "/runtime.json", json.dumps(self.runtime))
            self.put(DATA + "/sources/SOURCES.json", json.dumps(self.sources))
        sums = [f"{digest(p)}  {p.relative_to(self.box)}\n" for p in sorted(self.box.rglob("*"))
                if p.is_file() and p.name != "SHA256SUMS"]
        self.put("SHA256SUMS", "".join(sums))

    def make(self):
        return build(self.box, self.out, self.db, self.licenses)

    def test_scoped_reproducible_and_split_cli(self):
        self.add_runtime("yabridge", "yabridge", GPL3)
        self.runtime["components"]["yabridge"]["utility"] = "yabridgectl=2-3"
        cli = "runtime/yabridge/yabridgectl"
        file = self.put(cli, "separate")
        self.runtime["files"][cli] = self.record(file)
        self.add_package("yabridgectl", GPL3, [digest(file)], "2-3", "yabridge")
        self.add_package("wine-mono", GPL3, [])
        self.put("spdx/" + GPL3 + ".txt", "General text", self.licenses)
        self.put(DATA + "/notices/NOTICE.txt", "HOST_ONLY not-shipped")
        self.put("unrelated", "/home/PRIVATE")
        self.seal()
        first = self.make()
        self.assertFalse(first["publication_ready"])
        self.assertEqual(set(first["components"]), {"yabridge", "yabridgectl"})
        record = first["components"]["yabridgectl"]
        self.assertEqual(record["version"], "2-3")
        self.assertEqual(record["pacman"]["content_matches"], 1)
        self.assertEqual(record["documents"][0]["origin"], "spdx")
        self.assertIn("upstream-LICENSE", record["missing_files"])
        for path in self.out.rglob("*"):
            if path.is_file():
                self.assertNotRegex(path.read_text(), "PRIVATE|HOST_ONLY|машина|not-shipped|wine-mono|1700000000")
        second = self.root / "new"
        build(self.box, second, self.db, self.licenses)
        self.assertEqual((self.out / "SHA256SUMS").read_bytes(), (second / "SHA256SUMS").read_bytes())

    def test_dxvk_no_substitution_or_false_source(self):
        package = self.add_runtime("dxvk", "dxvk-bin", "zlib/libpng")
        self.put("zlib/LICENSE", "wrong project", self.licenses)
        self.put("dxvk-bin/LICENSE", "unowned", self.licenses)
        archive = DATA + "/sources/dxvk/fake.tar"
        self.sources["dxvk"]["archive"] = archive
        self.put(archive, "not a source tree /home/PRIVATE")
        self.seal()
        result = self.make()["components"]["dxvk-bin"]
        self.assertEqual(result["documents"], [])
        self.assertIn("upstream-LICENSE", result["missing_files"])
        self.assertIn("corresponding-source.tar", result["unverified_files"])
        self.assertEqual(result["source_status"], "unverified")
        self.assertFalse(result["source_archive"]["verified"])
        self.put("files", "%FILES%\nusr/share/licenses/dxvk-bin/LICENSE\n", package)
        self.out = self.root / "owned"
        result = self.make()["components"]["dxvk-bin"]
        self.assertEqual(result["documents"][0]["origin"], "package")
        self.assertIn("third-party-NOTICES", result["missing_files"])

    def test_conflicting_package_data(self):
        folder = self.add_runtime("wine", "wine-staging", "LGPL-2.1-or-later")
        self.put("desc", "%NAME%\nwine-staging\n\n%VERSION%\n1-1\n\n%LICENSE%\nPRIVATE_BUILDER\n", folder)
        self.seal()
        status = self.make()["components"]["wine-staging"]
        self.assertEqual(status["pacman"]["metadata"], "unrecognized_license")
        self.assertEqual(status["source_status"], "absent")
        self.assertNotIn("PRIVATE_BUILDER", (self.out / "source-kit.json").read_text())
        self.out = self.root / "wrong-version"
        self.sources["wine"]["version"] = "different"
        self.seal()
        with self.assertRaisesRegex(ValueError, "Версия"):
            self.make()
        self.assertFalse(self.out.exists())

    def test_wrong_version_and_unknown_source(self):
        folder = self.add_runtime("wine", "wine-staging", "LGPL-2.1-or-later")
        folder.rename(folder.with_name("wine-staging-99-9"))
        self.sources["wine"]["archive"] = DATA + "/sources/wine/no.tar"
        self.seal()
        record = self.make()["components"]["wine-staging"]
        self.assertEqual(record["version"], "1-1")
        self.assertEqual(record["pacman"]["metadata"], "missing")
        self.assertIn("LGPL-2.1-or-later.txt", record["missing_files"])
        self.assertIn("corresponding-source.tar", record["missing_files"])
        self.assertEqual(record["source_status"], "declared_but_missing")
        self.out = self.root / "rejected"
        self.sources["wine"]["archive"] = DATA + "/sources/wine/../../private"
        self.seal()
        with self.assertRaises(ValueError):
            self.make()
        self.assertFalse(self.out.exists())

    def test_lv2_relocation_and_edits(self):
        path = "sapistaEQv2.lv2/test.ttl"
        staged = self.put(f"{LV2}/{path}", "modified")
        original = "a" * 64
        self.add_package("eq10q", GPL3, [original])
        self.put(f"{LV2}/a-eq.lv2/a-eq.so", "built-in")
        self.put("lib/ardour9/ardour-9.8.10", "application")
        self.put(DATA + "/licenses/" + GPL2 + ".txt", "GPL2")
        self.put(DATA + "/licenses/" + GPL3 + ".txt", "GPL3")
        self.put(DATA + "/licenses/eq10q/README", "notice")
        meta = {"package": "eq10q", "version": "1-1", "licenses": [GPL3], "plugins": ["uri"],
                "ttl_edits": {"test.ttl": {"original_sha256": original}}, "host_libraries": ["PRIVATE"]}
        self.put(DATA + "/lv2.json", json.dumps({"schema": 1, "lv2_path": "lib/lv2",
                 "bundles": {"sapistaEQv2.lv2": meta, "calf.lv2": {"package": "calf"}},
                 "files": {"lib/lv2/" + path: self.record(staged)}}))
        self.seal()
        result = self.make()["components"]
        self.assertEqual(set(result), {"eq10q", "ardour-lv2"})
        self.assertEqual(result["ardour-lv2"]["version_kind"], "application")
        self.assertEqual(result["eq10q"]["pacman"]["original_matches"], 1)
        self.assertIn("bundle-changes.patch", result["eq10q"]["missing_files"])
        self.assertEqual(result["eq10q"]["changes"][LV2 + "/" + path]["after"], digest(staged))
        self.assertEqual(len(result["eq10q"]["documents"]), 3)

    def test_reject_dirty_output_links_leaks_and_tampering(self):
        self.add_runtime("yabridge", "yabridge", GPL3)
        doc = self.put(DATA + "/notices/yabridge/" + GPL3 + ".txt", "/home/PRIVATE")
        self.seal()
        with self.assertRaisesRegex(ValueError, "Непереносимый"):
            self.make()
        self.assertFalse(list(self.out.iterdir()))
        doc.unlink()
        doc.symlink_to(self.box / "runtime/yabridge/example")
        with self.assertRaisesRegex(ValueError, "ссылка"):
            self.make()
        doc.unlink()
        self.put("runtime/yabridge/example", "tampered")
        with self.assertRaisesRegex(ValueError, "сверки"):
            self.make()
        self.assertFalse(list(self.out.iterdir()))
        keep = self.put("keep", "existing", self.out)
        with self.assertRaisesRegex(ValueError, "пустой"):
            self.make()
        self.assertEqual(keep.read_text(), "existing")
        self.out = self.box / "invalid"
        with self.assertRaises(ValueError):
            self.make()


if __name__ == "__main__":
    unittest.main(verbosity=2)
