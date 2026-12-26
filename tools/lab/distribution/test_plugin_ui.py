#!/usr/bin/python3 -I
# SPDX-License-Identifier: GPL-3.0-or-later
"""Offline tests for plugin_ui.py. No loadable code in the fixtures."""
from collections import Counter
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

SCRIPT = Path(__file__).with_name("plugin_ui.py")
spec = importlib.util.spec_from_file_location("plugin_ui", SCRIPT)
ui = importlib.util.module_from_spec(spec)
spec.loader.exec_module(ui)

PREFIXES = f"""
@prefix l: <{ui.LV2}>.
@prefix view: <{ui.UI}> .
@prefix r: <http://www.w3.org/2000/01/rdf-schema#>.
@prefix p: <urn:test:>.
"""
MANIFEST = PREFIXES + """
p:dsp a l:Plugin; l:binary <dsp.so>; r:seeAlso <details.ttl>.
p:other a view:GtkUI; view:binary <does-not-exist.so>.
"""
X11 = """
p:dsp view:ui p:editor .
p:editor a view:X11UI; view:binary <editor.so>;
    l:requiredFeature <http://lv2plug.in/ns/ext/urid#map> .
"""


class PackageTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.data = self.root / "share/dawlab/lv2.json"
        self.data.parent.mkdir(parents=True)
        self.meta = {"plugins": ["urn:test:dsp"]}
        self.index = {"schema": 1, "plugins": 1, "lv2_path": "lib/lv2", "bundles": {"test.lv2": self.meta}}
        self.write_index()
        self.lib = self.root / ui.LIB
        self.bundle = self.root / ui.BANK / "test.lv2"
        self.bundle.mkdir(parents=True)
        for lib in (ui.SUIL, ui.YTK, ui.YDK, ui.X11):
            (self.lib / lib).write_bytes(b"not ELF")
        self.manifest = self.bundle / "manifest.ttl"
        self.manifest.write_text(MANIFEST)
        self.ttl = self.bundle / "details.ttl"
        self.ttl.write_text(PREFIXES + X11)
        self.editor = self.bundle / "editor.so"
        self.editor.write_bytes(b"not ELF")
        (self.bundle / "dsp.so").write_bytes(b"not ELF")

    def write_index(self):
        self.data.write_text(json.dumps(self.index))

    def item(self, expected):
        item, = ui.inventory(self.root)["plugins"]
        self.assertEqual(item["status"], expected, item)
        return item

    def cli(self, *args):
        return subprocess.run([sys.executable, "-IB", SCRIPT, self.root, *args],
                              capture_output=True, text=True, timeout=8)

    def test_only_metadata_opened(self):
        # Even the SO fixtures must not be opened for reading.
        actual = os.open
        reads = []

        def observe(path, flags, *args, **kwargs):
            if not flags & os.O_DIRECTORY:
                reads.append(path)
            return actual(path, flags, *args, **kwargs)

        with patch.object(os, "open", observe):
            info = self.item("candidate")
        self.assertEqual(sorted(reads), ["details.ttl", "lv2.json", "manifest.ttl"])
        self.assertEqual(info["editors"][0]["host"], "ytk_x11")

    def test_comments_strings_orphans_inline_and_ports_are_not_editors(self):
        self.ttl.write_text(PREFIXES + """
# p:dsp view:ui p:other.
p:dsp r:label "fragment # view:ui p:other." ;
    l:port [ r:label "port"; view:ui p:other ] ;
    l:extensionData <http://harrisonconsoles.com/lv2/inlinedisplay#interface> .
""")
        item = self.item("not_declared")
        self.assertTrue(item["inline_declared"])
        self.assertEqual(item["editors"], [])

    def test_removed_at_assembly(self):
        self.ttl.write_text(PREFIXES + "p:dsp a l:EQPlugin.")
        self.meta.update(interfaces={}, ttl_edits={"details.ttl": {"missing_ui": "gui/eq.so"}})
        self.write_index()
        self.assertEqual(self.item("removed_missing_binary")["removed_binaries"], ["gui/eq.so"])
        (self.bundle / "gui").mkdir()
        (self.bundle / "gui/eq.so").touch()
        self.assertEqual(self.item("unknown")["reason"], "stale_ttl_edits")

    def test_multiple_candidates_prioritize_x11_even_when_missing(self):
        self.ttl.write_text(PREFIXES + X11 + """
p:dsp view:ui p:other.
p:other a view:GtkUI.
""")
        (self.bundle / "does-not-exist.so").touch()
        self.editor.unlink()
        item = self.item("missing_binary")
        self.assertEqual(len(item["editors"]), 2)
        self.assertEqual(self.cli("--strict").returncode, 1)

    def test_host_files(self):
        target = self.lib / ui.SUIL
        target.rename(self.lib / "suil-real.so")
        target.symlink_to("suil-real.so")
        self.item("candidate")
        (self.lib / ui.X11).unlink()
        self.item("missing_host")
        (self.lib / ui.X11).symlink_to("../wrong")
        self.item("incompatible_path")

    def test_host_classes(self):
        for kind, state in (("GtkUI", "unknown"), ("Qt5UI", "incompatible_path"),
                            ("GhostUI", "unknown"), ("external", "candidate")):
            with self.subTest(kind=kind):
                self.ttl.write_text(PREFIXES + X11.replace("X11UI", kind))
                self.item(state)
        self.ttl.write_text(PREFIXES + X11.replace("http://lv2plug.in/ns/ext/urid#map", "urn:unknown"))
        self.assertEqual(self.item("unknown")["reason"], "unverified_required_feature")

    def test_paths_and_symlinks(self):
        for link in ("../editor.so", "%2e%2e/a.so", "/abs.so", "file:///editor.so", "http://foo/a.so"):
            with self.subTest(link=link):
                self.ttl.write_text(PREFIXES + X11.replace("editor.so", link))
                self.item("incompatible_path")
        self.ttl.write_text(PREFIXES + X11)
        self.editor.unlink()
        self.editor.symlink_to("dsp.so")
        self.item("incompatible_path")
        self.ttl.unlink()
        self.ttl.symlink_to("manifest.ttl")
        self.item("unknown")

    def test_nested_ui_metadata_and_cycles(self):
        inner = self.bundle / "views"
        inner.mkdir()
        self.ttl.write_text(PREFIXES + "p:dsp view:ui p:v. p:v r:seeAlso <views/ui.ttl>.")
        (inner / "ui.ttl").write_text(PREFIXES + """
p:v a view:X11UI; l:binary <panel.so>; r:seeAlso <ui.ttl>.
""")
        self.assertEqual(self.item("missing_binary")["editors"][0]["binaries"], ["views/panel.so"])
        (inner / "panel.so").touch()
        self.item("candidate")

    def test_incomplete_or_conflicting_metadata(self):
        for text in ("p:dsp view:ui p:absent.", "p:dsp view:ui [ a view:X11UI ] .",
                     "p:dsp view:ui p:bad", "p:dsp r:seeAlso <../elsewhere.ttl>.",
                     "p:dsp r:seeAlso <https://example.invalid/x.ttl>.",
                     "p:dsp r:seeAlso <dsp.so>.", "p:dsp view:ui p:bad. p:bad a view:GtkUI."):
            with self.subTest(text=text):
                self.ttl.write_text(PREFIXES + text)
                self.item("unknown")
        self.ttl.write_text(PREFIXES + X11)
        self.meta["interfaces"] = {}
        self.write_index()
        self.assertTrue(self.item("unknown")["inventory_conflict"])

    def test_invalid_index_and_limits(self):
        self.index["plugins"] = 2
        self.write_index()
        self.assertEqual(self.cli("--json").returncode, 2)
        self.meta["plugins"].append("urn:test:dsp")
        self.write_index()
        with self.assertRaises(ValueError):
            ui.inventory(self.root)
        self.data.write_text('{"schema":1,"schema":1}')
        with self.assertRaises(ValueError):
            ui.inventory(self.root)
        self.data.write_text("a" * (4 * 1024 * 1024 + 1))
        with self.assertRaises(ValueError):
            ui.inventory(self.root)

    def test_json_and_russian_summary(self):
        result = self.cli("--json", "--strict")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout)["counts"], {"candidate": 1})
        self.assertIn("Редакторы LV2", self.cli().stdout)


    def test_inventory_must_reflect_manifest(self):
        self.manifest.write_text(MANIFEST + "p:extra a l:Plugin.")
        self.assertEqual(self.cli("--strict").returncode, 1)
        self.assertEqual(ui.inventory(self.root)["bundles"]["test.lv2"]["unlisted"], ["urn:test:extra"])

    def test_no_follow_parent_or_fifo(self):
        self.ttl.unlink()
        os.mkfifo(self.ttl)
        self.item("unknown")
        renamed = self.bundle.with_suffix(".elsewhere")
        self.bundle.rename(renamed)
        self.bundle.symlink_to(renamed)
        self.item("unknown")


def check_package(path):
    """Acceptance for the extended 267-plugin Linux package, only when requested."""
    raw = json.loads(ui.Package(path).inspect("share/dawlab/lv2.json", read=True))
    run = subprocess.run([sys.executable, "-IB", SCRIPT, path, "--json", "--strict"],
                         text=True, capture_output=True, timeout=40, check=True)
    data = json.loads(run.stdout)
    test = unittest.TestCase()
    test.assertEqual(data["mode"], "metadata_only")
    test.assertEqual(data["total"], 267)
    test.assertEqual(data["counts"], {"candidate": 198, "not_declared": 52, "removed_missing_binary": 17})
    rows = data["plugins"]
    test.assertEqual({(p["bundle"], p["uri"]) for p in rows},
                     {(name, uri) for name, info in raw["bundles"].items() for uri in info["plugins"]})
    test.assertEqual(len(rows), 267)
    for p in rows:
        test.assertFalse(p["inventory_conflict"])
        test.assertEqual(p["dsp_file"], "present")
        if p["bundle"] == "lsp-plugins.lv2":
            editor, = p["editors"]
            test.assertTrue(p["inline_declared"])
            test.assertEqual(editor["types"], [ui.UI + "X11UI"])
            test.assertEqual(editor["host"], "ytk_x11")
            test.assertEqual(editor["suil_rank"], 2)
            test.assertEqual(editor["binaries"], ["lsp-plugins-lv2ui.so"])
            test.assertEqual(p["status"], "candidate")
        else:
            test.assertEqual(p["editors"], [])
            test.assertFalse(p["inline_declared"])
            test.assertEqual(p["status"], {"calf.lv2": "not_declared",
                                           "sapistaEQv2.lv2": "removed_missing_binary"}[p["bundle"]])
    test.assertEqual(Counter(file for p in rows for file in p["removed_binaries"]),
                     {"gui/eq10q_gui.so": 8, "gui/dynamics_gui.so": 6,
                      "gui/matrix_ms_gui.so": 2, "gui/bassup_gui.so": 1})
    print("PASS  267 URI / 198 X11 / 52 Calf / 17 EQ10Q")


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "--package":
        check_package(Path(sys.argv[2]))
    else:
        unittest.main()
