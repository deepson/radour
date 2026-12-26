#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Offline tests for generated release contexts. Explicit paths enable the real fixture."""

import argparse
import json
from copy import deepcopy
from pathlib import Path
import shlex
import shutil
import subprocess
import tempfile
import unittest

from release import (ABI, APP, ARCH, DSP, HERE, LV2, POINT, REF, RUNTIME, UI, Platform, check_builds,
                     documents, generate, lsp_files, recipe, stage_provider, verify)
from release_calf import RECIPE, calf_files, check_calf
from release_elf import digest


class ReleaseTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.env = {"HOME": str(self.root), "TMPDIR": str(self.root), "LC_ALL": "C", "PATH": "/usr/bin:/bin",
                    "XDG_DATA_HOME": str(self.root / "data"), "XDG_CONFIG_HOME": str(self.root / "config"),
                    "XDG_CACHE_HOME": str(self.root / "cache")}
        self.stage = self.root / "staging"
        self.stage.mkdir()
        self.builds = self.root / "builds"

    def test_contract(self):
        app = json.loads((HERE / (APP + ".json")).read_text())
        self.assertEqual(app["finish-args"], ["--no-inherit-permissions", "--socket=x11", "--socket=pulseaudio"])
        point = app["add-extensions"][POINT]
        self.assertTrue(point["subdirectories"] and point["no-autodownload"])
        self.assertNotIn("add-ld-path", point)
        self.assertNotIn("merge-dirs", point)
        for name in ("LSP", "EQ10Q", "Calf"):
            data = recipe(name)
            self.assertEqual(data["id"], POINT + "." + name)
            self.assertEqual(data["branch"], point["version"])
            self.assertEqual(data["runtime"], APP)
            self.assertEqual(data["runtime-version"], app["branch"])
            self.assertEqual(data["sdk"], app["sdk"])
            self.assertTrue(data["build-extension"])
            self.assertNotIn("finish-args", data)
            self.assertNotIn("command", data)
            prefix = "/app/" + point["directory"] + "/" + name
            self.assertEqual(data["build-options"], {"prefix": prefix, "no-debuginfo": True, "strip": False})
            module, = data["modules"]
            self.assertEqual(module["sources"], [{"type": "dir", "path": "payload", "dest": "payload"}])
            arch, guard, *deps, copy = module["build-commands"]
            if name == "Calf":
                fluid, = deps
                self.assertEqual(fluid, "test -f /app/lib/libfluidsynth.so.3")
                probe = fluid.replace("/app/", "./app/")
                self.assertNotEqual(subprocess.run(["sh", "-ec", probe], cwd=self.root, env=self.env).returncode, 0)
                lib = self.root / "app/lib/libfluidsynth.so.3"
                lib.parent.mkdir(parents=True)
                lib.touch()
                subprocess.run(["sh", "-ec", probe], check=True, cwd=self.root, env=self.env)
            else:
                self.assertFalse(deps)
            self.assertEqual(copy, 'cp -R payload/lv2 payload/share "$FLATPAK_DEST/"')
            for cpu, dest, ok in [(ARCH, prefix, True), ("wrong", prefix, False), (ARCH, "/app/bin", False)]:
                result = subprocess.run(["sh", "-ec", arch + "\n" + guard], cwd=self.root,
                                        env=dict(self.env, FLATPAK_ARCH=cpu, FLATPAK_DEST=dest))
                self.assertEqual(result.returncode == 0, ok)
        for invalid in ("calf", "../bin", "LSP:bad"):
            with self.assertRaises(ValueError):
                recipe(invalid)

    def test_documents(self):
        meta = {"source_included": False, "license_documents": ["GPL-2.0-or-later.txt", "LGPL-2.0-or-later.txt"],
                "notices": ["calf/AUTHORS", "calf/README.md", "calf/About.html"]}
        self.assertEqual(len(documents("Calf", meta)), 6)
        meta["source_included"] = True
        with self.assertRaises(ValueError):
            documents("Calf", meta)
        meta["license_documents"].extend("calf/recipe/" + name for name in
                                         ("COPYING", "COPYING.GPL", "COPYING.ASSETS", "CC-BY-SA-4.0.txt"))
        meta["notices"].extend(["calf/recipe/AUTHORS", "calf/recipe/README.txt"])
        docs = documents("Calf", meta)
        self.assertEqual(len(docs), 14)
        self.assertTrue({RECIPE + "source.tar.gz", RECIPE + "calf-resources.json"} <= docs)
        for key in ("notices", "license_documents"):
            for extra in ("../bin", "eq10q/README", "calf/recipe/EXTRA", meta[key][0]):
                with self.assertRaises(ValueError):
                    documents("Calf", dict(meta, **{key: [*meta[key], extra]}))

    def test_calf_links(self):
        uri = "http://calf.sourceforge.net/plugins/Test"
        meta = {"binaries": {"calf.so": {}}, "plugins": [uri], "interfaces": {}, "presets": []}
        manifest = self.root / "manifest.ttl"
        detail = self.root / "Test.ttl"
        detail.touch()
        content = ("@prefix lv2: <http://lv2plug.in/ns/lv2core#> .\n"
                   "@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n"
                   f"<{uri}> a lv2:Plugin ; lv2:binary <calf.so> ; rdfs:seeAlso <Test.ttl> .\n")
        manifest.write_text(content)
        self.assertEqual(calf_files(self.root, meta)[uri]["binary"], "calf.so")
        for bad in (content.replace("calf.so", "../calf.so"), content.replace("Test.ttl", "file:///tmp/Test.ttl")):
            manifest.write_text(bad)
            with self.assertRaises(ValueError):
                calf_files(self.root, meta)
        manifest.write_text(content)
        detail.write_text(content)
        with self.assertRaises(ValueError):
            calf_files(self.root, meta)

    def test_turtle(self):
        prefix = ("@prefix lv2: <http://lv2plug.in/ns/lv2core#> .\n"
                  "@prefix ui: <http://lv2plug.in/ns/extensions/ui#> .\n"
                  "@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n")
        uri = "http://lsp-plug.in/plugins/lv2/test"
        ui = "http://lsp-plug.in/ui/lv2/test"
        manifest = (f"<{uri}> a lv2:Plugin ; lv2:binary <{DSP}> ; rdfs:seeAlso <test.ttl> .\n"
                    f"<{ui}> a ui:X11UI ; lv2:binary <{UI}> ; rdfs:seeAlso <test.ttl> .\n")
        detail = (f"<{uri}> lv2:binary <{DSP}> ; ui:ui <{ui}> .\n"
                  f"<{ui}> a ui:X11UI ; ui:binary <{UI}> .\n")
        meta = {"binaries": {DSP: {}, UI: {}}, "plugins": [uri], "interfaces": {uri: [UI]}}
        (self.root / DSP).touch()
        (self.root / UI).touch()
        (self.root / "manifest.ttl").write_text(prefix + manifest)
        folder = self.root / "bundle"
        folder.mkdir()
        for name in (DSP, UI, "manifest.ttl"):
            (self.root / name).rename(folder / name)
        ttl = folder / "test.ttl"
        ttl.write_text(prefix + detail)
        self.assertEqual(lsp_files(folder, meta)[uri]["ui"], ui)
        for bad in ("../lib.so", "file:///usr/lib/a.so", "https://example.invalid/a.so"):
            ttl.write_text(prefix + detail.replace(UI, bad))
            with self.assertRaises(ValueError):
                lsp_files(folder, meta)

    def test_binding_and_payload(self):
        name = "LSP"
        payload = self.stage / name / "payload"
        payload.mkdir(parents=True)
        (payload / "lv2").mkdir()
        (payload / "lv2/a").write_bytes(b"fixture")
        ext = self.builds / name
        shutil.copytree(payload, ext / "files")
        meta = ext / "metadata"
        value = f"[Runtime]\nname={POINT}.LSP\n[ExtensionOf]\nref={REF}\n"
        report = {"application": {"staged": False},
                  "extensions": {name: {"id": POINT + ".LSP", "blocked_by": []}}}
        meta.write_text(value)
        check_builds(self.stage, self.builds, report)
        for bad in (value.replace(REF, REF + "-old"), value.replace("[Runtime]", "[Runtime]\nruntime=wrong"),
                    value + "[Environment]\nLD_PRELOAD=evil\n",
                    value + "[Context]\nshared=network;\n", value + "[Extension Bad]\ndirectory=bin\n"):
            meta.write_text(bad)
            with self.assertRaises(ValueError):
                check_builds(self.stage, self.builds, report)
        meta.write_text(value)
        (ext / "files/lv2/a").write_bytes(b"changed")
        with self.assertRaises(ValueError):
            check_builds(self.stage, self.builds, report)

    def test_real(self):
        if BOX is None:
            self.skipTest("Укажите --box и --platform для проверки поставки")
        report = generate(BOX, Platform(PLATFORM), self.stage, with_app=True)
        self.assertFalse(report["publication_ready"])
        self.assertEqual(len(report["application"]["builtins"]), 7)
        self.assertEqual(report["extensions"]["Calf"]["plugins"], 52)
        data = json.loads((BOX / "share/dawlab/lv2.json").read_bytes())
        meta = data["bundles"]["calf.lv2"]
        portable = meta["source_included"]
        calf = report["extensions"]["Calf"]
        fluid_present = Platform(PLATFORM).path("libfluidsynth.so.3").is_file()
        self.assertEqual("libfluidsynth.so.3" in calf["blocked_by"], not fluid_present)
        if portable:
            self.assertEqual(calf["blocked_by"], [] if fluid_present else ["libfluidsynth.so.3"])
            self.assertTrue(calf["portable_resources"])
            sums = {line[66:]: line[:64] for line in (BOX / "SHA256SUMS").read_text().splitlines()}
            for rel in (RECIPE + "source.tar.gz", RECIPE + "COPYING.ASSETS", RECIPE + "calf-resources.json",
                        LV2 + "/calf.lv2/resources/sf2/Motor.sf2"):
                with self.assertRaisesRegex(ValueError, "Контрольная сумма"):
                    stage_provider(BOX, self.root / "bad", "calf.lv2", data, {**sums, rel: "0" * 64}, Platform(PLATFORM))
        else:
            self.assertIn("/usr/share/calf", calf["blocked_by"][0])
            self.assertFalse((self.stage / "Calf").exists())
        studio = self.stage / "Studio"
        app = self.builds / "Studio/files"
        app.mkdir(parents=True)
        parent = json.loads((studio / (APP + ".json")).read_text())
        self.assertEqual(parent, json.loads((HERE / (APP + ".json")).read_text()))
        for command in parent["modules"][0]["build-commands"]:
            subprocess.run(["sh", "-ec", command], check=True, cwd=studio, env=dict(self.env, FLATPAK_DEST=str(app)))
        (app.parent / "metadata").write_text(
            f"[Application]\nname={APP}\nruntime={RUNTIME}\ncommand=dawlab-studio\n"
            f"[Context]\nsockets=x11;pulseaudio;\n[Extension {POINT}]\ndirectory=extensions/LV2\n"
            f"version={ABI}\nsubdirectories=true\nno-autodownload=true\nautodelete=true\n")
        providers = ["LSP", "EQ10Q"] + (["Calf"] if portable else [])
        covered = set()
        for name in providers:
            info = report["extensions"][name]
            context = self.stage / name
            manifest = json.loads((context / (info["id"] + ".json")).read_text())
            self.assertEqual(manifest, recipe(name, platform_fluid=fluid_present))
            target = self.builds / name
            # Exercise the entire command sequence with /app redirected into this fixture.
            dest = app / "extensions/LV2" / name
            dest.mkdir()
            env = dict(self.env, FLATPAK_ARCH=ARCH, FLATPAK_DEST=str(dest))
            commands = manifest["modules"][0]["build-commands"]
            script = "\n".join(commands).replace('"/app/', '"$TEST_APP/').replace(" /app/", ' "$TEST_APP"/')
            env["TEST_APP"] = str(app)
            if info["blocked_by"]:
                result = subprocess.run(["sh", "-ec", script], cwd=context, env=env)
                self.assertNotEqual(result.returncode, 0)
                self.assertFalse(list(dest.iterdir()))
                # Copy only to inspect the blocked draft. Never pretend that the ABI is present.
                script = commands[-1]
            subprocess.run(["sh", "-ec", script], check=True, cwd=context, env=env)
            target.mkdir()
            dest.rename(target / "files")
            (target / "metadata").write_text(f"[Runtime]\nname={info['id']}\n[ExtensionOf]\nref={REF}\n")
            files = target / "files"
            verify(context / "payload", files)
            index = json.loads((files / "share/dawlab/extension.json").read_text())
            for rel, sha in index["files"].items():
                original = "lib/" + rel if rel.startswith("lv2/") else rel
                self.assertEqual(digest(files / rel), sha)
                self.assertEqual(data["files"][original]["sha256"], sha)
                covered.add(original)
        if portable:
            self.assertEqual(covered, set(data["files"]))
            target = self.builds / "Calf"
            if calf["blocked_by"]:
                with self.assertRaisesRegex(ValueError, "Заблокирован Calf"):
                    check_builds(self.stage, self.builds, report)
                target = target.rename(self.root / "draft")
            files = target / "files"
            bundle = files / "lv2/calf.lv2"
            index = json.loads((files / "share/dawlab/extension.json").read_text())
            self.assertEqual(index["origin"], meta)
            self.assertEqual(set(index["upgrade"]["origins"]), set(index["files"]))
            self.assertEqual(len(index["plugins"]), 52)
            self.assertEqual(len(index["origin"]["presets"]), 77)
            self.assertEqual(bool(index["elf"]["calf.so"].get("unresolved")), not fluid_present)
            for doc in documents("Calf", meta):
                self.assertIn(doc, index["files"])
            bad = deepcopy(meta)
            bad["source_members"]["source/upgrade_calf.py"]["sha256"] = "0" * 64
            with self.assertRaisesRegex(ValueError, "исходники Calf"):
                check_calf(files, bad, data["files"], bundle)
        check_builds(self.stage, self.builds, report)
        duplicate = app / LV2 / "lsp-plugins.lv2"
        duplicate.mkdir()
        with self.assertRaisesRegex(ValueError, "Повторная"):
            check_builds(self.stage, self.builds, report)
        duplicate.rmdir()
        override = app / "lib/ardour9/libfftw3.so.3"
        override.touch(exist_ok=False)
        with self.assertRaisesRegex(ValueError, "Перекрыта"):
            check_builds(self.stage, self.builds, report)
        override.unlink()

        # Redirect /app to a disposable copy. The real editor is never launched.
        probe = self.root / "probe"
        flags = subprocess.check_output(["pkg-config", "--cflags", "--libs", "lilv-0"], env=self.env, text=True)
        subprocess.run(["cc", "-Wall", "-Werror", HERE / "release_probe.c", "-o", probe, *shlex.split(flags)],
                       env=self.env, cwd=self.root, check=True)
        isolated = self.root / "app"
        (isolated / "lib/ardour9").mkdir(parents=True)
        (isolated / "lib/lv2").mkdir()
        (isolated / "extensions/LV2").mkdir(parents=True)
        (self.root / "usr/lib/lv2").mkdir(parents=True)
        probe.rename(isolated / "lib/ardour9/dawlab-main")
        launcher = self.root / "launch"
        launcher.write_text((app / "bin/dawlab-studio").read_text().replace("/app/", '"$HOME"/app/')
                            .replace("/usr/lib/lv2", '"$HOME"/usr/lib/lv2'))
        expected = {}
        scans = [(None, 0), ("EQ10Q", 17), ("LSP", 215)]
        if portable:
            # Metadata-only scan of the draft. It is still blocked for real deployment.
            if calf["blocked_by"]:
                (self.root / "draft").rename(self.builds / "Calf")
            scans.append(("Calf", 267))
        for name, count in scans:
            if name:
                mount = isolated / "extensions/LV2" / name
                (self.builds / name / "files").rename(mount)
                index = json.loads((mount / "share/dawlab/extension.json").read_text())
                for uri, record in index["plugins"].items():
                    rel = "lv2/" + index["extension"]["bundle"] + "/" + record["binary"]
                    expected[uri] = ((mount / rel).as_uri(), "1" if name == "LSP" else "0")
            result = subprocess.check_output(["sh", launcher], cwd=self.root, text=True,
                                            env=dict(self.env, LV2_PATH="untrusted"))
            self.assertEqual(len(result.splitlines()), count)
            actual = {u: (p, n) for u, p, n in (line.split("\t") for line in result.splitlines())}
            self.assertEqual(actual, expected)


BOX = PLATFORM = None
if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--box", type=Path)
    parser.add_argument("--platform", type=Path)
    args = parser.parse_args()
    if bool(args.box) != bool(args.platform):
        parser.error("Нужны оба пути")
    if args.box:
        BOX, PLATFORM = args.box.resolve(), args.platform.resolve()
    unittest.main(argv=[__file__], verbosity=2)
