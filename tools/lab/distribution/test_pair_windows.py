#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Two synthetic local profiles. No actual Studio process or Wine."""
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import unittest
from xml.etree import ElementTree as ET

import pair_windows
import test_launch_windows as fixture


class TestPair(unittest.TestCase):
    def setUp(self):
        c = self.c = fixture.StudioTests()
        c.setUp()
        self.addCleanup(c.doCleanups)
        self.tool = c.lib / "dawlab-pair-windows"
        shutil.copyfile(pair_windows.__file__, self.tool)
        self.tool.chmod(0o700)
        self.cache = Path(c.env["XDG_CACHE_HOME"]) / "dawlab9/vst"
        self.cache.mkdir(parents=True)
        self.prefixes = [c.prefix, c.home / "Плагины 2"]
        self.args = []
        self.wrappers = []
        self.indices = []
        for i, prefix in enumerate(self.prefixes):
            self.args += ["--prefix", prefix]
            c.prefix = prefix
            c.revision(("vst2",))
            wrapper = c.folder / "home/.vst/yabridge/Keys.so"
            self.wrappers.append(wrapper)
            index = self.cache / (hashlib.sha1(bytes(wrapper)).hexdigest() + "-x64.v2i")
            self.indices.append(index)
            self.fresh(i, 100 + i)

    def fresh(self, i, *ids):
        path = self.wrappers[i]
        link = path.with_suffix(".dll")
        stamp = pair_windows.stamp
        root = ET.Element("VST2Cache", version="1", binary=str(path), arch="x86_64")
        root.set("dawlab-module-stat", stamp(path.stat()))
        root.set("dawlab-windows-stat", stamp(link.lstat()) + ":" + stamp(link.stat()))
        for key in ids:
            ET.SubElement(root, "VST2Info", id=str(key))
        ET.ElementTree(root).write(self.indices[i], encoding="utf-8")

    def invoke(self, *args, error=None):
        p = subprocess.run([self.tool, *self.args, *args], env=self.c.env, cwd=self.c.base,
                           timeout=12, capture_output=True)
        self.assertEqual(p.returncode, 1 if error else 0, (p.stdout, p.stderr))
        doc = json.loads(p.stdout)
        if error:
            self.assertFalse(self.c.started.exists())
            self.assertIn(error, doc["error"])
        return doc

    def test_preview_and_one_shot(self):
        before = fixture.snapshot(self.c.base)
        report = self.invoke()
        self.assertEqual(before, fixture.snapshot(self.c.base))
        self.assertEqual(report, self.invoke())
        self.assertEqual([x["modules"][0]["ids"] for x in report["profiles"]], [[100], [101]])
        self.assertNotIn("do-not-echo", json.dumps(report))
        env, args = self.invoke("--launch", "--confirm-sha256", report["sha256"])
        self.assertEqual(args, [])
        self.assertNotIn("WINEPREFIX", env)
        self.assertEqual(env["WINEDEBUG"], "-all")
        self.assertEqual(env["WINELOADER"], str(self.c.wine))
        self.assertEqual(env["DAWLAB_WINDOWS_VST2"], str(self.wrappers[0].parent))
        self.assertEqual(env["DAWLAB_WINDOWS_VST2_SECOND"], str(self.wrappers[1].parent))
        self.assertNotIn("DAWLAB_WINDOWS_VST3", env)
        self.assertNotIn(str(self.wrappers[1].parent), env["LXVST_PATH"])

    def test_conflicting_shell_ids(self):
        self.fresh(0, -1, 200)
        self.fresh(1, 100, 2**32-1)
        self.invoke(error="Повторный VST2 ID")
        self.fresh(1, 100, 100)
        self.invoke(error="Повторный VST2 ID")

    def test_rescan_between_preview_and_launch(self):
        sha = self.invoke()["sha256"]
        self.fresh(1, 887)
        self.invoke("--launch", "--confirm-sha256", sha, error="изменился")
        self.invoke("--launch", error="вместе")

    def test_no_cache_and_changed_dll(self):
        self.indices[0].unlink()
        self.invoke(error="кэш")
        self.fresh(0, 100)
        self.wrappers[1].with_suffix(".dll").touch()
        self.invoke(error="кэш")

    def test_untrusted_or_invalid_cache(self):
        index = self.indices[0]
        index.chmod(0o666)
        self.invoke(error="кэш")
        index.chmod(0o600)
        index.write_text('<!DOCTYPE a><VST2Cache/>')
        self.invoke(error="кэш")
        index.unlink()
        index.symlink_to(self.indices[1])
        self.invoke(error="кэш")

    def test_group_and_implicit_prefix(self):
        (self.wrappers[0].parent.parent / "yabridge.toml").write_text('["*.so"]' + "\n" + 'group="one"')
        self.invoke(error="yabridge.toml")
        self.args[-1] = self.prefixes[0]
        self.invoke(error="невложенных")

    def test_changed_dll_mapping(self):
        self.c.env["DAWLAB_WINDOWS_DATA_HOME"] = "/wrong"
        self.invoke(error="активное окружение")
        del self.c.env["DAWLAB_WINDOWS_DATA_HOME"]
        target = self.wrappers[1].with_suffix(".dll").resolve()
        (target.parent / "dosdevices").mkdir()
        self.invoke(error="префикс")


if __name__ == "__main__":
    unittest.main()
