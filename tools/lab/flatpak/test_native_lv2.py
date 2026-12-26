#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Offline tests for the unified native LV2 extension, with optional real lv2-45 fixture."""

import argparse
import configparser
import json
from pathlib import Path
import shlex
import shutil
import subprocess
import tarfile
import tempfile
import unittest

from native_lv2 import (APP, ARCH, ARCHIVE, BRANCH, DIRECTORY, ID, INDEX, LV2, PIN, POINT, PREFIX,
                        REF, RUNTIME, check_build, checked_input, digest, generate, manifest, pack)

HERE = Path(__file__).resolve().parent


class NativeLV2(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.env = {"HOME": str(self.root), "TMPDIR": str(self.root), "LC_ALL": "C", "PATH": "/usr/bin:/bin",
                    "XDG_DATA_HOME": str(self.root / "data"), "XDG_CONFIG_HOME": str(self.root / "config"),
                    "XDG_CACHE_HOME": str(self.root / "cache")}
        self.source = self.root / "source"
        self.source.mkdir()
        (self.source / "lib").mkdir()
        (self.source / "lib/file").write_bytes(b"fixture")

    def test_archive_and_guards(self):
        name = "lib/file"
        info = {name: {"size": 7, "sha256": digest(self.source / name)}}
        checksum = pack(self.source, info, self.root / "one.tar")
        (self.source / name).chmod(0o755)
        self.assertEqual(checksum, pack(self.source, info, self.root / "two.tar"))
        (self.source / name).write_bytes(b"changed")
        with self.assertRaisesRegex(ValueError, "Изменение"):
            pack(self.source, info, self.root / "bad.tar")
        data = manifest(checksum)
        module, = data.pop("modules")
        self.assertEqual(data, {
            "id": "org.dawlab.Studio.LinuxAudio.Native", "branch": "26.08",
            "runtime": APP, "runtime-version": BRANCH, "sdk": "org.freedesktop.Sdk",
            "build-extension": True, "separate-locales": False,
            "build-options": {"prefix": "/app/extensions/LinuxAudio/Native", "strip": False, "no-debuginfo": True}})
        self.assertEqual(module["sources"], [{"type": "archive", "path": ARCHIVE, "sha256": checksum,
                                              "strip-components": 0}])
        cpu, target, fluid, copy = module["build-commands"]
        self.assertEqual(fluid, "test -f /app/lib/libfluidsynth.so.3")
        self.assertEqual(copy, 'cp -R lib share "$FLATPAK_DEST/"')
        for arch, dest, ok in [(ARCH, PREFIX, True), ("wrong", PREFIX, False), (ARCH, "/app/bin", False)]:
            proc = subprocess.run(["sh", "-ec", cpu + "\n" + target], cwd=self.root,
                                  env=dict(self.env, FLATPAK_ARCH=arch, FLATPAK_DEST=dest))
            self.assertEqual(proc.returncode == 0, ok)

    def test_refuse_tamper(self):
        index = self.source / INDEX
        index.parent.mkdir(parents=True)
        index.write_text("{}")
        with self.assertRaisesRegex(ValueError, "опись"):
            checked_input(self.source)
        build = self.root / "result"
        shutil.copytree(self.source, build / "files")
        meta = build / "metadata"
        value = f"[Runtime]\nname={ID}\nruntime={RUNTIME}\n[ExtensionOf]\nref={REF}\n"
        meta.write_text(value)
        check_build(self.source, build)
        for bad in (value.replace(REF, REF + "-old"), value.replace(RUNTIME, RUNTIME + "-old"),
                    value + "directory=bin\n", value + "[Context]\nshared=network;\n", value + "[Environment]\nLD_PRELOAD=evil\n",
                    value + "[Extension Bad]\ndirectory=bin\n"):
            meta.write_text(bad)
            with self.assertRaises(ValueError):
                check_build(self.source, build)
        meta.write_text(value)
        (build / "files/lib/file").write_text("different")
        with self.assertRaises(ValueError):
            check_build(self.source, build)
        (build / "files/lib/file").unlink()
        (build / "files/lib/file").symlink_to(self.source / "lib/file")
        with self.assertRaises(ValueError):
            check_build(self.source, build)

    def test_flatpak_finish(self):
        if not shutil.which("flatpak", path=self.env["PATH"]):
            self.skipTest("Нет CLI Flatpak")
        # No build-init, repository, installed app or SDK. Only serialize mock metadata.
        for kind in ("Application", "Runtime"):
            folder = self.root / kind
            (folder / "var").mkdir(parents=True)
            meta = folder / "metadata"
            if kind == "Application":
                (folder / "files" / DIRECTORY).mkdir(parents=True)
                meta.write_text(f"[Application]\nname={APP}\nruntime={RUNTIME}\n")
                flags = [f"--extension={ID}={k}={str(v).lower() if isinstance(v, bool) else v}"
                         for k, v in POINT.items()]
                flags += ["--command=dawlab-studio", "--socket=x11", "--socket=pulseaudio"]
            else:
                shutil.copytree(self.source, folder / "files")
                meta.write_text(f"[Runtime]\nname={ID}\nruntime={RUNTIME}\n[ExtensionOf]\nref={REF}\n")
                flags = []
            subprocess.run(["flatpak", "build-finish", "--no-exports", "--no-inherit-permissions", *flags, folder],
                           check=True, env=self.env, cwd=self.root)
            if kind == "Application":
                data = configparser.ConfigParser()
                data.read(meta)
                self.assertEqual(dict(data["Extension " + ID]),
                                 {"directory": DIRECTORY, "version": "26.08", "no-autodownload": "true",
                                  "autodelete": "true"})
                self.assertEqual(set(data["Context"]), {"sockets"})
                self.assertEqual(set(data["Context"]["sockets"].strip(";").split(";")), {"x11", "pulseaudio"})
            else:
                check_build(self.source, folder)

    def test_lv2_45(self):
        if not ARGS:
            self.skipTest("Нужны --source, --platform и --studio")
        result = self.root / "kit"
        result.mkdir()
        report = generate(ARGS.source, ARGS.platform, result, ARGS.studio)
        self.assertFalse(report["publication_ready"])
        self.assertEqual(report["source_index_sha256"], PIN)
        self.assertEqual(len(report["abi"]["roots"]), 20)
        self.assertEqual(set(report["abi"]["missing"]), {"libfluidsynth.so.3"})
        self.assertFalse(report["abi"]["closed"])
        self.assertEqual(report["abi"]["abi_issues"], [])
        self.assertEqual(list(report["abi"]["unresolved"]), ["box/lib/lv2/calf.lv2/calf.so"])
        stage = self.root / "stage"
        (stage / "lib/ardour9").mkdir(parents=True)
        (stage / "lib/ardour9/libm.so.6").write_text("wrong")
        with self.assertRaisesRegex(ValueError, "перекрывает"):
            generate(ARGS.source, ARGS.platform, result, stage=stage)
        parent = result / "Studio"
        recipe = json.loads((parent / (APP + ".json")).read_text())
        self.assertEqual(recipe["add-extensions"], {ID: POINT})
        self.assertEqual(recipe["finish-args"], ["--no-inherit-permissions", "--socket=x11", "--socket=pulseaudio"])
        self.assertEqual(len(list((parent / "studio" / LV2).iterdir())), 7)
        context = result / "Native"
        recipe = json.loads((context / (ID + ".json")).read_text())
        archive = context / ARCHIVE
        self.assertEqual(recipe, manifest(digest(archive)))
        with tarfile.open(archive, "r:") as stream:
            members = stream.getmembers()
            self.assertEqual(len(members), 947)
            self.assertTrue(all(m.isfile() and not m.uid and not m.gid and not m.mtime
                                and not Path(m.name).is_absolute() and ".." not in Path(m.name).parts for m in members))
        unpacked = self.root / "unpacked"
        unpacked.mkdir()
        subprocess.run(["tar", "-xf", archive], env=self.env, cwd=unpacked, check=True)
        # Run the real copy operation with a disposable destination. Test the guards separately.
        build = self.root / "extension"
        files = build / "files"
        files.mkdir(parents=True)
        copy = recipe["modules"][0]["build-commands"][-1]
        self.assertEqual(copy, 'cp -R lib share "$FLATPAK_DEST/"')
        subprocess.run(["sh", "-ec", copy], env=dict(self.env, FLATPAK_DEST=str(files)),
                       cwd=unpacked, check=True)
        (build / "metadata").write_text(f"[Runtime]\nname={ID}\n[ExtensionOf]\nref={REF}\n")
        check_build(ARGS.source, build)

        # Only the small metadata probe is present at the launcher's executable path.
        app = self.root / "app"
        (app / "lib/ardour9").mkdir(parents=True)
        (app / "lib/lv2").mkdir()
        (self.root / "usr/lib/lv2").mkdir(parents=True)
        flags = subprocess.check_output(["pkg-config", "--cflags", "--libs", "lilv-0"], env=self.env, text=True)
        subprocess.run(["cc", "-Wall", "-Werror", HERE / "release_probe.c", "-o", app / "lib/ardour9/dawlab-main",
                        *shlex.split(flags)], cwd=self.root, env=self.env, check=True)
        launcher = self.root / "launch"
        launcher.write_text((parent / "dawlab-studio").read_text().replace("/app/", '"$HOME"/app/')
                            .replace("/usr/lib/lv2", '"$HOME"/usr/lib/lv2'))

        def scan():
            result = subprocess.check_output(["sh", launcher], cwd=self.root, text=True,
                                             env=dict(self.env, LV2_PATH="untrusted"))
            return [line.split("\t") for line in result.splitlines()]

        self.assertFalse(scan())
        mount = app / DIRECTORY
        mount.parent.mkdir(parents=True)
        files.rename(mount)
        rows = scan()
        self.assertEqual(len(rows), 267)
        data = json.loads((mount / INDEX).read_text())
        expected = {uri: (name, spec) for name, spec in data["bundles"].items() for uri in spec["plugins"]}
        self.assertEqual({uri for uri, _, _ in rows}, set(expected))
        for uri, binary, count in rows:
            name, spec = expected[uri]
            self.assertIn(binary, {(mount / "lib/lv2" / name / f).as_uri() for f in spec["binaries"]})
            self.assertEqual(int(count), len(spec["interfaces"].get(uri, [])))
        mount.rename(files)
        self.assertFalse(scan())


ARGS = None
if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("source", "platform", "studio"):
        parser.add_argument("--" + name, type=lambda s: Path(s).resolve())
    args = parser.parse_args()
    if any(vars(args).values()):
        if not all(vars(args).values()):
            parser.error("Нужны все три пути")
        ARGS = args
    unittest.main(argv=[__file__], verbosity=2)
