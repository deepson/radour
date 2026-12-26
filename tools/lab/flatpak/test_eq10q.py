#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Offline importer tests. --box and --platform enable the pinned EQ10Q DSP test."""

import argparse
import json
from pathlib import Path
import shlex
import shutil
import subprocess
import tempfile
import unittest

from eq10q import (ARCH, BUNDLE, HERE, ID, INDEX, LICENSES, RECIPE, REPORT, RUNTIME,
                   check_app, generate, sha, verify)


class ImportTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.box = self.root / "source box"
        self.runtime = self.root / "platform"
        self.lib = self.runtime / "files/lib" / f"{ARCH}-linux-gnu"
        self.bundle = self.box / "lib/lv2" / BUNDLE
        self.env = {"HOME": str(self.root), "TMPDIR": str(self.root), "LC_ALL": "C",
                    "PATH": "/usr/bin:/bin", "XDG_DATA_HOME": str(self.root / "data"),
                    "XDG_CONFIG_HOME": str(self.root / "config"), "XDG_CACHE_HOME": str(self.root / "cache")}

    def run_tool(self, *args, **kwargs):
        return subprocess.check_output(args, cwd=self.root, env=self.env, text=True, **kwargs)

    def fixture(self):
        self.lib.mkdir(parents=True)
        self.bundle.mkdir(parents=True)
        (self.runtime / "metadata").write_text(f"[Runtime]\nruntime={RUNTIME}\n")
        # No libc, host lookup or execution. Only the ELF dependency graph is used.
        self.provider("float amplify(float x) { return x; }")
        self.run_tool("cc", "-nostdlib", "-fPIC", "-shared", "-x", "c", "-", "-L", self.lib,
                      "-l:libprobe.so.1", "-o", self.bundle / "probe.so",
                      input="extern float amplify(float); float lv2_descriptor(void){return amplify(1);}")
        uri = "http://eq10q.sourceforge.net/probe"
        declaration = f"<{uri}> a <http://lv2plug.in/ns/lv2core#Plugin> .\n"
        (self.bundle / "manifest.ttl").write_text(declaration +
            f"<{uri}> <http://www.w3.org/2000/01/rdf-schema#seeAlso> <test.ttl> .\n")
        (self.bundle / "test.ttl").write_text(declaration +
            f"<{uri}> <http://lv2plug.in/ns/lv2core#binary> <probe.so> .\n")
        licenses = ["GPL-2.0-or-later.txt", "GPL-3.0-or-later.txt"]
        for doc in [*licenses, "eq10q/README", "NOTICE.txt"]:
            path = self.box / LICENSES / doc
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text("test only")
        meta = {"package": "eq10q", "architecture": ARCH, "version": "fixture",
                "license_documents": licenses, "notices": ["eq10q/README"],
                "plugins": [uri], "interfaces": {}, "materialized_links": {},
                "binaries": {"probe.so": {"needed": ["libprobe.so.1"]}}}
        self.index = {"schema": 1, "lv2_path": "lib/lv2", "set": "test", "bundles": {BUNDLE: meta},
                      "publication_ready": False, "limitations": [], "publication_blockers": ["test"]}
        self.refresh()

    def provider(self, code):
        self.run_tool("cc", "-nostdlib", "-fPIC", "-shared", "-x", "c", "-",
                      "-Wl,-soname,libprobe.so.1", "-o", self.lib / "libprobe.so.1", input=code)

    def refresh(self):
        self.index["files"] = {
            str(f.relative_to(self.box)): {"sha256": sha(f.read_bytes()), "size": f.stat().st_size}
            for f in self.box.rglob("*") if f.is_file() and f != self.box / INDEX}
        (self.box / INDEX).write_text(json.dumps(self.index))

    def stage(self, context):
        manifest = json.loads((context / RECIPE).read_text())
        module, = manifest.pop("modules")
        self.assertEqual(manifest, {
            "id": "org.dawlab.Studio.LV2.EQ10Q", "branch": "lv2-1-26.08",
            "runtime": "org.dawlab.Studio", "runtime-version": "26.08",
            "sdk": "org.freedesktop.Sdk", "build-extension": True, "separate-locales": False,
            "build-options": {"no-debuginfo": True, "strip": False, "prefix": "/app/extensions/LV2/EQ10Q"}})
        self.assertEqual(module, {
            "name": "eq10q", "buildsystem": "simple",
            "build-commands": ['cp -R payload/lv2 payload/share "$FLATPAK_DEST/"'],
            "sources": [{"type": "dir", "path": "payload", "dest": "payload"}]})
        point = json.loads((HERE / "org.dawlab.Studio.json").read_text())["add-extensions"][ID.rsplit(".", 1)[0]]
        self.assertEqual(point["version"], manifest["branch"])
        self.assertEqual("/app/" + point["directory"] + "/EQ10Q", manifest["build-options"]["prefix"])
        dest = self.root / "moved tree" / manifest["build-options"]["prefix"].lstrip("/")
        dest.mkdir(parents=True)
        subprocess.run(["sh", "-ec", module["build-commands"][0]], cwd=context,
                       env=dict(self.env, FLATPAK_DEST=str(dest)), check=True)
        verify(context / "payload", dest)
        return dest

    def test_roundtrip(self):
        self.fixture()
        context = self.root / "context"
        pin = sha((self.box / INDEX).read_bytes())
        cli = ["python3", "-B", HERE / "eq10q.py", self.box, self.runtime, "--sha256", pin]
        self.run_tool(*cli, "--output", context)
        dest = self.stage(context)
        self.run_tool(*cli, "--verify-files", dest)
        report = json.loads((dest / REPORT).read_text())
        self.assertFalse(report["publication_ready"])
        self.assertEqual(report["source_index_sha256"], pin)
        self.assertEqual(report["dependencies"]["libraries"]["libprobe.so.1"]["required_by"], ["probe.so"])
        app = self.root / "app"
        (app / "bin").mkdir(parents=True)
        shutil.copyfile(HERE / "dawlab-studio", app / "bin/dawlab-studio")
        check_app(app, report)
        (app / "lib/ardour9").mkdir(parents=True)
        (app / "lib/ardour9/libprobe.so.1").touch()
        with self.assertRaisesRegex(ValueError, "перекрывает"):
            check_app(app, report)
        (dest / REPORT).write_text("{}")
        with self.assertRaises(ValueError):
            verify(context / "payload", dest)
        (dest / "bin").mkdir()
        with self.assertRaisesRegex(ValueError, "пути"):
            verify(context / "payload", dest)

    def test_invalid_source(self):
        self.fixture()
        context = self.root / "context"
        with self.assertRaisesRegex(ValueError, "SHA-256"):
            generate(self.box, self.runtime, context, "bad")
        ttl = self.bundle / "test.ttl"
        ttl.write_text(ttl.read_text().replace("<probe.so>", "<../probe.so>"))
        with self.assertRaisesRegex(ValueError, "SHA-256"):
            generate(self.box, self.runtime, context)
        self.refresh()
        with self.assertRaisesRegex(ValueError, "ссылка"):
            generate(self.box, self.runtime, context)
        ttl.unlink()
        ttl.symlink_to(self.box / INDEX)
        with self.assertRaisesRegex(ValueError, "Ссылка"):
            generate(self.box, self.runtime, context)

    def test_incompatible_runtime(self):
        self.fixture()
        self.index["bundles"][BUNDLE]["binaries"]["probe.so"]["needed"] = []
        self.refresh()
        with self.assertRaisesRegex(ValueError, "DT_NEEDED"):
            generate(self.box, self.runtime, self.root / "context")
        self.index["bundles"][BUNDLE]["binaries"]["probe.so"]["needed"] = ["libprobe.so.1"]
        self.refresh()
        self.provider("float unrelated(void) {return 1;}")
        with self.assertRaisesRegex(ValueError, "amplify"):
            generate(self.box, self.runtime, self.root / "context")
        lib = self.lib / "libprobe.so.1"
        lib.unlink()
        with self.assertRaises(FileNotFoundError):
            generate(self.box, self.runtime, self.root / "context")
        lib.symlink_to(self.bundle / "probe.so")
        with self.assertRaisesRegex(ValueError, "вне платформы"):
            generate(self.box, self.runtime, self.root / "context")

    def test_box(self):
        if not BOX:
            self.skipTest("Укажите --box и --platform для локального набора")
        context = self.root / "actual"
        report = generate(BOX, PLATFORM, context)
        dest = self.stage(context)
        self.assertEqual(len(report["plugins"]), 17)
        self.assertFalse(report["publication_ready"])
        self.assertEqual(len(report["bundle"]["ttl_edits"]), 17)
        self.assertEqual(report["source_index_sha256"], sha((BOX / INDEX).read_bytes()))
        self.assertEqual({p.name for p in (dest / "lv2").iterdir()}, {BUNDLE})
        self.assertEqual(len(report["files"]), 39)
        self.assertNotIn(str(BOX), (dest / REPORT).read_text())
        deps = report["dependencies"]
        self.assertEqual(set(deps["libraries"]),
                         {"libc.so.6", "libm.so.6", "libfftw3.so.3", "ld-linux-x86-64.so.2"})
        self.assertEqual(len(deps["libraries"]["libfftw3.so.3"]["plugins"]), 8)
        self.assertIn("GLIBC_ABI_DT_RELR", deps["objects"]["eq1qm.so"]["versions"]["libc.so.6"])
        # Refuse to execute a different build, even with a matching self-reported inventory.
        snapshot = {k: v for k, v in report["files"].items() if k.startswith("lv2/")}
        self.assertEqual(sha(json.dumps(snapshot, sort_keys=True).encode()),
                         "790b7aa44b5fcfccba6c211b32fd26a53d99e873398077a6f682314723b6f3d5")
        flags = self.run_tool("pkg-config", "--cflags", "--libs", "lilv-0")
        self.run_tool("cc", "-std=c99", "-Wall", "-Wextra", "-Werror", HERE / "test_eq10q_host.c",
                      "-o", "host", *shlex.split(flags), "-lm")
        shutil.rmtree(context)
        result = subprocess.check_output([self.root / "host"], cwd=self.root, text=True,
                                         env=dict(self.env, LV2_PATH=str(dest / "lv2")))
        self.assertEqual(sorted(result.splitlines()), sorted(report["plugins"]))


BOX = PLATFORM = None
if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--box", type=Path)
    parser.add_argument("--platform", type=Path)
    args = parser.parse_args()
    if bool(args.box) != bool(args.platform):
        parser.error("Нужны оба пути")
    BOX, PLATFORM = args.box, args.platform
    unittest.main(argv=[__file__], verbosity=2)
