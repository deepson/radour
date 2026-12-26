#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Offline contract and native Lilv test. Run with python3 -B test_flatpak.py."""

import configparser
import json
from pathlib import Path
import platform
import shlex
import shutil
import subprocess
import tempfile
import unittest

from prepare import APP, BUNDLE, GAIN, HERE, check_build, check_gain, prepare

POINT = APP + ".LV2"
DIRECTORY = "extensions/LV2"
ABI = "lv2-1-26.08"
SDK = "org.freedesktop.Sdk"
OPTIONS = ["--no-inherit-permissions", "--socket=x11", "--socket=pulseaudio"]


def read_manifest(name):
    def unique(pairs):
        if len(pairs) != len(dict(pairs)):
            raise ValueError("Повторный ключ JSON")
        return dict(pairs)
    return json.loads((HERE / (name + ".json")).read_text(), object_pairs_hook=unique)


class Contract(unittest.TestCase):
    def setUp(self):
        self.app = read_manifest(APP)
        self.gain = read_manifest(GAIN)
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.env = {"HOME": tmp.name, "PATH": "/usr/bin:/bin", "LC_ALL": "C",
                    "TMPDIR": tmp.name, "XDG_DATA_HOME": tmp.name + "/data",
                    "XDG_CONFIG_HOME": tmp.name + "/config", "XDG_CACHE_HOME": tmp.name + "/cache"}

    def manifests(self):
        # Closed recipes. Check before executing any shell from the manifests.
        common = {"sdk": SDK, "separate-locales": False, "runtime-version": "26.08"}
        app = self.app.copy()
        gain = self.gain.copy()
        studio, = app.pop("modules")
        plugin, = gain.pop("modules")
        self.assertEqual(app, {
            **common, "id": "org.dawlab.Studio", "runtime": "org.freedesktop.Platform",
            "branch": "26.08", "command": "dawlab-studio", "finish-args": OPTIONS,
            "add-extensions": {POINT: {"directory": DIRECTORY, "version": ABI,
                                      "subdirectories": True, "no-autodownload": True,
                                      "autodelete": True}},
        })
        self.assertEqual(gain, {
            **common, "id": POINT + ".Gain", "runtime": APP, "branch": ABI,
            "build-extension": True, "build-options": {"no-debuginfo": True, "prefix": "/app/" + DIRECTORY + "/Gain"},
        })
        self.assertEqual(studio, {
            "name": "studio", "buildsystem": "simple",
            "sources": [{"type": "dir", "path": "studio", "dest": "studio"},
                        {"type": "file", "path": app["command"]}],
            "build-commands": [
                'cp -a studio/lib studio/share studio/etc "$FLATPAK_DEST/"',
                'install -Dm755 dawlab-studio "$FLATPAK_DEST/bin/dawlab-studio"',
                'install -d "$FLATPAK_DEST/extensions/LV2"',
            ]})
        self.assertEqual(plugin, {
            "name": "gain", "buildsystem": "simple",
            "sources": [{"type": "file", "path": p} for p in ("gain.c", "lv2.h", "manifest.ttl")],
            "build-commands": [
                "cc -std=c99 -O2 -fPIC -shared -Wl,-z,defs -o gain.so gain.c",
                f'install -Dm644 -t "$FLATPAK_DEST/{BUNDLE}" gain.so manifest.ttl',
            ]})

    def test_refuse_overrides(self):
        for target, key, value in [
            (self.app, "command", "extensions/LV2/Gain/bin/dawlab-studio"),
            (self.app, "finish-args", OPTIONS + ["--filesystem=home"]),
            (self.app, "finish-args", OPTIONS + ["--share=network"]),
            (self.app, "finish-args", OPTIONS + ["--talk-name=org.freedesktop.Flatpak"]),
            (self.app["add-extensions"][POINT], "directory", "extensions/../bin"),
            (self.app["add-extensions"][POINT], "add-ld-path", "lib"),
            (self.app["add-extensions"][POINT], "merge-dirs", "bin"),
            (self.gain, "id", APP + ".Other.Gain"),
            (self.gain, "branch", "lv2-2-26.08"),
            (self.gain, "runtime-version", "25.08"),
            (self.gain["build-options"], "prefix", "/app/bin"),
            (self.gain["modules"][0], "build-commands", ["cp gain.so /app/bin/dawlab-studio"]),
        ]:
            with self.subTest(key=key):
                original = target.copy()
                target[key] = value
                with self.assertRaises(AssertionError):
                    self.manifests()
                target.clear()
                target.update(original)

    def test_flatpak_metadata(self):
        self.manifests()
        if not shutil.which("flatpak", path=self.env["PATH"]):
            self.skipTest("Нет CLI Flatpak")
        # Only finalize a scratch directory. No repository, SDK, installation or export.
        arch = platform.machine()
        meta = self.root / "metadata"
        meta.write_text(f"[Application]\nname={APP}\nruntime={self.app['runtime']}/{arch}/26.08\n"
                        f"sdk={SDK}/{arch}/26.08\n")
        (self.root / "files/bin").mkdir(parents=True)
        (self.root / "var").mkdir()
        point = self.app["add-extensions"][POINT]
        args = [f"--extension={POINT}={k}={str(v).lower() if isinstance(v, bool) else v}"
                for k, v in point.items()]
        subprocess.run(["flatpak", "build-finish", "--no-exports", "--command=" + self.app["command"],
                        *self.app["finish-args"], *args, self.root], env=self.env, check=True)
        metadata = configparser.ConfigParser()
        metadata.read(meta)
        self.assertEqual(metadata["Application"]["command"], "dawlab-studio")
        self.assertEqual(set(metadata["Context"]["sockets"].strip(";").split(";")), {"x11", "pulseaudio"})
        section = metadata["Extension " + POINT]
        self.assertEqual(section["directory"], DIRECTORY)
        self.assertEqual(section["version"], ABI)
        self.assertTrue(section.getboolean("subdirectories"))
        self.assertTrue(section.getboolean("no-autodownload"))

    def install(self, manifest, context, dest):
        dest.mkdir(parents=True)
        module, = manifest["modules"]
        for source in module["sources"]:
            self.assertTrue((context / source["path"]).exists())
        for cmd in module["build-commands"]:
            subprocess.run(["/bin/sh", "-ec", cmd], env=dict(self.env, FLATPAK_DEST=str(dest)),
                           cwd=context, check=True)

    def test_native(self):
        self.manifests()
        prefix = self.root / "input"
        for name in ("etc", "lib", "share"):
            (prefix / name / "ardour9").mkdir(parents=True)
        binary = prefix / "lib/ardour9/ardour-9.8.0"
        flags = subprocess.check_output(["pkg-config", "--cflags", "--libs", "lilv-0", "lv2"],
                                        env=self.env, text=True)
        subprocess.run(["cc", "-Wall", "-Werror", HERE / "test_host.c", "-o", binary,
                        *shlex.split(flags)], env=self.env, check=True)
        header = subprocess.check_output(["pkg-config", "--variable=includedir", "lv2"],
                                         env=self.env, text=True).strip()
        stage = self.root / "studio-src"
        escape = binary.parent / "escape"
        escape.symlink_to("../../etc")
        with self.assertRaises(ValueError):
            prepare("app", prefix, stage)
        escape.unlink()
        prepare("app", prefix, stage)
        app = self.root / "app"
        self.install(self.app, stage, app)
        command = app / "bin/dawlab-studio"
        before = {p: p.read_bytes() for p in app.rglob("*") if p.is_file()}
        # Substitute just the sandbox roots for this synthetic host, including system LV2.
        launcher = self.root / "launch"
        launcher.write_text(command.read_text().replace("/app/", '"$HOME"/app/')
                            .replace("/usr/lib/lv2", '"$HOME"/usr/lib/lv2'))
        base = f"{app}/lib/lv2:{self.root}/usr/lib/lv2"
        (app / "lib/lv2").mkdir()
        (self.root / "usr/lib/lv2").mkdir(parents=True)
        run = ["/bin/sh", launcher, "argument with spaces"]
        subprocess.run(run, env=dict(self.env, EXPECTED_LV2_PATH=base), cwd=self.root, check=True)

        src = self.root / "gain-src"
        prepare("gain", Path(header) / "lv2/core/lv2.h", src)
        dest = self.root / self.gain["build-options"]["prefix"].lstrip("/")
        self.install(self.gain, src, dest)
        check_gain(dest)
        self.assertEqual(before, {p: p.read_bytes() for p in before})
        subprocess.run(run, env=dict(self.env, EXPECT_GAIN="1", EXPECTED_LV2_PATH=base + f":{dest}/lv2"),
                       cwd=self.root, check=True)

        # Exercise the post-build checker with simulated build directories.
        app_build = self.root / "app-build"
        ext_build = self.root / "gain-build"
        shutil.copytree(app, app_build / "files", ignore=shutil.ignore_patterns("Gain"))
        shutil.copytree(dest, ext_build / "files")
        (ext_build / "files/manifest.json").write_text(json.dumps(self.gain))
        arch = platform.machine()
        (app_build / "metadata").write_text(
            f"[Application]\nname={APP}\ncommand=dawlab-studio\nruntime=org.freedesktop.Platform/{arch}/26.08\n"
            f"[Context]\nsockets=x11;pulseaudio;\n[Extension {POINT}]\ndirectory={DIRECTORY}\n"
            f"version={ABI}\nsubdirectories=true\nno-autodownload=true\nautodelete=true\n")
        meta = ext_build / "metadata"
        meta.write_text(f"[Runtime]\nname={GAIN}\n[ExtensionOf]\nref=app/{APP}/{arch}/26.08\n")
        check_build(app_build, ext_build)
        app_meta = app_build / "metadata"
        original = app_meta.read_text()
        for addition in ("[Environment]\nLD_PRELOAD=/app/extensions/LV2/Gain/gain.so\n",
                         "[Extension org.dawlab.Studio.Bad]\ndirectory=bin\n"):
            app_meta.write_text(original + addition)
            with self.assertRaises(ValueError):
                check_build(app_build, ext_build)
        app_meta.write_text(original)
        meta.write_text(meta.read_text().replace("/26.08", "/25.08"))
        with self.assertRaises(ValueError):
            check_build(app_build, ext_build)

        (dest / "bin").mkdir()
        impostor = dest / "bin/dawlab-studio"
        impostor.write_text("#!/bin/sh\nexit 1\n")
        impostor.chmod(0o755)
        subprocess.run(run, env=dict(self.env, EXPECT_GAIN="1", EXPECTED_LV2_PATH=base + f":{dest}/lv2"),
                       cwd=self.root, check=True)
        with self.assertRaises(ValueError):
            check_gain(dest)
        shutil.rmtree(dest / "bin")
        so = dest / BUNDLE / "gain.so"
        data = bytearray(so.read_bytes())
        data[18:20] = b"\0\0"
        so.write_bytes(data)
        with self.assertRaisesRegex(ValueError, "ELF"):
            check_gain(dest)
        subprocess.run(["cc", "-x", "c", "-shared", "-o", so, "-"], input=b"int wrong;",
                       env=self.env, cwd=self.root, check=True)
        with self.assertRaisesRegex(ValueError, "LV2"):
            check_gain(dest)
        so.unlink()
        so.symlink_to(binary)
        with self.assertRaises(ValueError):
            check_gain(dest)


if __name__ == "__main__":
    unittest.main(verbosity=2)
