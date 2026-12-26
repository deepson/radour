#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Exercise the local packager with a synthetic Waf-style tree. Never launch the DAW."""
from contextlib import redirect_stdout
import io
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest
from unittest import mock

import assemble as a


def write(path, data="", executable=False):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(data, encoding="utf-8")
    if executable:
        path.chmod(0o755)
    return path


def native(path):
    path.parent.mkdir(parents=True, exist_ok=True)
    shutil.copy("/usr/bin/true", path)
    return path


class Tests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.work = Path(tmp.name)
        self.studio = self.work / "Waf prefix"
        self.lib = self.studio / a.LIB
        self.out = self.work / "Сборка 01"
        self.lv2 = self.work / "LV2"
        self.runtime = self.work / "Add-on"
        write(self.studio / "bin/ardour9", f'exec "{self.lib}/ardour-9.8.10" "$@"\n', True)
        write(self.studio / "bin/ardour9-lua", str(self.lib), True)
        write(self.studio / "start.sh", str(self.lib), True)
        wrapper = write(self.lib / "utils/ardour-util.sh", str(self.lib), True)
        for name in a.TOOLS:
            (self.studio / "bin" / name).symlink_to(wrapper)
            native(self.lib / "utils" / name)
        for name in a.HELPERS:
            write(self.lib / name, "#!/usr/bin/python3 -I\n", True)
        for name in ("ardour-9.8.9", "ardour-9.8.10", "ardour-9.8.31", "hardour-9.8.10",
                     "hardour-9.8.31", "luasession", "libardour.so.3.0.0",
                     "backends/libdummy_audiobackend.so", "LV2/a-eq.lv2/a-eq.so"):
            native(self.lib / name)
        (self.lib / "libardour.so.3").symlink_to("libardour.so.3.0.0")
        for group in a.MODULES:
            (self.lib / group).mkdir(exist_ok=True)
        for name in ("ardour.keys", "ardour.menus", "clearlooks.ardoursans.rc", "clearlooks.rc",
                     "default_ui_config", "system_config"):
            write(self.studio / a.CONFIG / name)
        write(self.lib / "LV2/a-eq.lv2/manifest.ttl")
        write(self.studio / a.DATA / "locale/ru/LC_MESSAGES/ardour9.mo")
        self.art = Path("web_surfaces/builtin/mixer/ardour-toolkit-theme/images/knob/background.svg")
        write(self.studio / a.DATA / self.art, '<svg inkscape:export-filename="/private/location" id="a"/>')
        self.bundle = self.lv2 / "lib/lv2/sample.lv2"
        write(self.bundle / "manifest.ttl")
        native(self.bundle / "sample.so")
        write(self.lv2 / a.DOC / "licenses/sample.txt", "Example license")
        write(self.runtime / a.DOC / "licenses/add-on.txt", "Another license")
        write(self.runtime / "runtime/sample", "Optional runtime fixture")
        (self.runtime / "runtime/link").symlink_to(self.runtime / "runtime/sample")

    def build(self, **options):
        with redirect_stdout(io.StringIO()):
            a.assemble(self.studio, self.out, **options)

    def rejected(self, **options):
        with self.assertRaises((ValueError, OSError, RuntimeError)):
            self.build(**options)
        self.assertFalse(os.path.lexists(self.out))
        self.assertEqual(list(self.work.glob(".dawlab-*")), [])

    def test_move_and_invoke(self):
        # The source contains absolute paths and abandoned builds in both directions.
        self.build()
        moved = self.out.rename(self.work / "Другая папка Звук 9")
        # No source prefix remains available to the scripts.
        self.studio.rename(self.work / "retired")
        library = moved / a.LIB
        self.assertEqual([p.name for p in library.glob("ardour-9.*")], ["ardour-9.8.10"])
        self.assertEqual([p.name for p in library.glob("hardour-*")], ["hardour-9.8.10"])
        for name in a.HELPERS:
            self.assertTrue(os.access(library / name, os.X_OK))
        for script in ("start.sh", "bin/ardour9", "bin/ardour9-lua", a.LIB / "utils/ardour-util.sh"):
            self.assertNotIn(str(self.studio), (moved / script).read_text())
        for p in moved.rglob("*"):
            if p.is_symlink():
                self.assertFalse(os.path.isabs(os.readlink(p)))
                self.assertTrue(p.resolve(strict=True).is_relative_to(moved))
        # Substitute only the synthetic ELF stand-ins after checking the package.
        for command, target in [("start.sh", "ardour-9.8.10"), ("bin/ardour9", "ardour-9.8.10"),
                                ("bin/ardour9-lua", "luasession"),
                                *((f"bin/{tool}", f"utils/{tool}") for tool in a.TOOLS)]:
            write(library / target,
                  '#!/bin/bash\nset -eu\nprintf "%s\\n" "$0" "$ARDOUR_DLL_PATH" "$ARDOUR_CONFIG_PATH" '
                  '"$ARDOUR_DATA_PATH" "$ARDOUR_SELF" "$LD_LIBRARY_PATH" "$@"\n', True)
            args = ["аргумент с пробелами", "$HOME *", "--flag"]
            output = subprocess.check_output([moved / command, *args], cwd=self.work,
                                             env={"PATH": "/usr/bin:/bin", "LC_ALL": "C"}, encoding="utf-8")
            self.assertEqual(output.splitlines(), [str(library / target), str(library), str(moved / a.CONFIG),
                                                   str(moved / a.DATA), str(moved / "start.sh"), str(library), *args])

    def test_private_files_are_out_of_scope(self):
        sentinel = self.work / "private"
        sentinel.mkdir()
        for name in ("Examples", "home", ".cache", "share/ardour9/extra", "share/ardour9/templates/personal"):
            p = self.studio / name
            p.parent.mkdir(parents=True, exist_ok=True)
            p.symlink_to(sentinel, target_is_directory=True)
        for name in ("mcp/personal.profile", "export/personal.preset", "scripts/personal.lua",
                     "templates/test.ardour", "templates/test.history"):
            write(self.studio / a.DATA / name, "PRIVATE")
        for name in ("mcp/user.profile", "export/CD only.preset"):
            write(self.studio / a.DATA / name, "PRIVATE")
        self.build()
        for name in ("mcp/user.profile", "export/CD only.preset"):
            self.assertEqual((self.out / a.DATA / name).read_bytes(), (a.ROOT / "share" / name).read_bytes())
        for name in ("Examples", "home", ".cache", "share/ardour9/extra", "share/ardour9/templates/personal"):
            self.assertFalse(os.path.lexists(self.out / name))
        self.assertNotIn("personal", (self.out / "SHA256SUMS").read_text())
        self.assertEqual((self.out / a.DATA / self.art).read_text(), '<svg id="a"/>')

    def test_payloads_and_manifest(self):
        self.build(lv2=self.lv2, runtime=self.runtime)
        self.assertTrue((self.out / a.LIB / "LV2/sample.lv2/manifest.ttl").is_file())
        self.assertEqual(os.readlink(self.out / "runtime/link"), "sample")
        self.assertEqual((self.out / "runtime/link").read_text(), "Optional runtime fixture")
        for name in ("licenses/sample.txt", "licenses/add-on.txt", "licenses/DAWLab-GPL-3.0.txt"):
            self.assertTrue((self.out / a.DOC / name).is_file())
        self.assertEqual((self.out / "COPYING").read_bytes(), (a.ROOT / "COPYING").read_bytes())
        dependencies = (self.out / a.DOC / "DEPENDENCIES.txt").read_text()
        self.assertIn("libc.so.6", dependencies)
        self.assertNotIn(str(self.work), dependencies)
        manifest = (self.out / "SHA256SUMS").read_text().splitlines()
        files = {str(p.relative_to(self.out)) for p in self.out.rglob("*") if p.is_file()}
        self.assertEqual({line.split("  ", 1)[1] for line in manifest}, files - {"SHA256SUMS"})
        subprocess.run(["sha256sum", "--quiet", "--check", "SHA256SUMS"], cwd=self.out, check=True)

    def test_project_kit(self):
        kit = self.work / "Kit"
        launcher = write(kit / "bin/dawlab-new-project", "#!/bin/bash\nexit 0\n", True)
        data = kit / a.DOC / "new-project"
        for name in a.PROJECT_ASSETS[:-1]:
            write(data / name, "asset")
        self.rejected(projects=kit)
        last = data / a.PROJECT_ASSETS[-1]
        last.symlink_to(data / a.PROJECT_ASSETS[0])
        self.rejected(projects=kit)
        last.unlink()
        write(last, "asset")
        write(data / "previous.ardour", "private")
        write(kit / "bin/extra", "ignored", True)
        self.build(projects=kit)
        self.assertEqual({p.name for p in (self.out / a.DOC / "new-project").iterdir()}, set(a.PROJECT_ASSETS))
        self.assertFalse((self.out / "bin/extra").exists())
        self.assertTrue(os.access(self.out / launcher.relative_to(kit), os.X_OK))
        self.assertIn("  bin/dawlab-new-project\n", (self.out / "SHA256SUMS").read_text())

    def test_no_overwrite(self):
        self.out.mkdir()
        with self.assertRaises(FileExistsError):
            self.build()
        stage = self.work / "racing-stage"
        stage.mkdir()
        with self.assertRaises(FileExistsError):
            a.publish(stage, self.out)
        self.assertTrue(stage.is_dir())
        self.out = self.studio / "nested"
        self.rejected()

    def test_links(self):
        link = self.lib / "libardour.so.3"
        for target in ("../../outside", "/etc/passwd", "absent", "libardour.so.3"):
            link.unlink()
            link.symlink_to(target)
            self.rejected()

    def test_source_directory_link(self):
        (self.studio / a.DATA / "scripts").symlink_to(self.work)
        self.rejected()

    def test_module_collision(self):
        write(self.runtime / a.DOC / "licenses/sample.txt", "overlap")
        self.rejected(lv2=self.lv2, runtime=self.runtime)
        self.bundle.rename(self.bundle.parent / "a-eq.lv2")
        self.rejected(lv2=self.lv2)

    def test_invalid_module(self):
        write(self.bundle / "sample.so", "invalid ELF")
        self.rejected(lv2=self.lv2)
        (self.runtime / "runtime/external").symlink_to("/private")
        self.rejected(runtime=self.runtime)

    def test_missing_dependency(self):
        missing = subprocess.CompletedProcess([], 0, stdout=b"libmissing.so => not found\n")
        with mock.patch.object(a.subprocess, "run", return_value=missing):
            self.rejected()


if __name__ == "__main__":
    unittest.main(verbosity=2)
