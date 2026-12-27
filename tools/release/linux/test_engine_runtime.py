# SPDX-License-Identifier: GPL-3.0-or-later
"""Test staging with dummy files, without executing an ELF or Waf."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import engine_runtime as runtime


class InstalledEngine(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name).resolve()
        self.host = self.root / "kit/GPUI/host"
        self.links = self.host / "lib"
        self.links.mkdir(parents=True)
        self.lib = self.root / "build/libs"
        self.lib.mkdir(parents=True)

    def test_patchfiles_are_private_to_the_selected_tree(self):
        folder = self.root / "share/patchfiles"
        folder.mkdir(parents=True)
        other = self.root / "elsewhere"
        other.mkdir()
        (other / "External.midnam").write_bytes(b"external")
        (folder / "README").write_bytes(b"not a patch")
        (folder / "more").symlink_to(other, target_is_directory=True)
        (folder / "Example.midnam").write_bytes(b"1")
        with self.assertRaisesRegex(ValueError, "missing general MIDI"):
            runtime.patchfiles(self.root)
        (folder / "MIDI.midnam").write_bytes(b"2")
        self.assertEqual(runtime.patchfiles(self.root), [
            Path("share/patchfiles/Example.midnam"), Path("share/patchfiles/MIDI.midnam")])
        (folder / "Out.midnam").symlink_to(other / "External.midnam")
        with self.assertRaisesRegex(ValueError, "invalid MIDI patch"):
            runtime.patchfiles(self.root)
        (folder / "Out.midnam").unlink()
        (folder / "Empty.midnam").touch()
        with self.assertRaisesRegex(ValueError, "invalid MIDI patch"):
            runtime.patchfiles(self.root)

    def test_external_link_cannot_be_packaged(self):
        other = self.root / "private"
        other.write_bytes(b"untouched")
        (self.links / "libardour.so.3").symlink_to(other)
        with self.assertRaisesRegex(ValueError, "invalid Waf link"):
            runtime.stage(self.root, self.host)
        self.assertEqual(other.read_bytes(), b"untouched")
        self.assertFalse((self.host / "ardour").exists())

    def test_developer_links_survive_failed_staging(self):
        so = self.lib / "libardour.so"
        so.write_bytes(b"elf")
        link = self.links / "libardour.so.3"
        link.symlink_to(so)
        with self.assertRaisesRegex(ValueError, "system_config"):
            runtime.stage(self.root, self.host)
        self.assertTrue(link.samefile(so))
        self.assertEqual(list(self.host.iterdir()), [self.links])

    def test_real_files_cannot_be_replaced(self):
        data = self.links / "existing"
        data.write_bytes(b"saved")
        with self.assertRaisesRegex(ValueError, "invalid Waf link"):
            runtime.stage(self.root, self.host)
        self.assertEqual(data.read_bytes(), b"saved")

    @patch.object(runtime.subprocess, "check_output")
    def test_loader_paths(self, readelf):
        readelf.return_value = "(RPATH) Library rpath: [$ORIGIN/lib]\n(NEEDED) Shared library: [libtest.so.1]"
        self.assertEqual(list(runtime.dependencies("fixture")), ["libtest.so.1"])
        for entry in ("(RUNPATH) [/home/build]", "(RPATH) [$ORIGIN/lib:]", "(NEEDED) [../test.so]"):
            with self.subTest(entry=entry), self.assertRaises(ValueError):
                readelf.return_value = entry
                list(runtime.dependencies("fixture"))


class KitSelection(unittest.TestCase):
    def test_explicit_kit_is_shared_by_launcher_and_offline_commands(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            launch = root / "run.sh"
            shutil.copy2(Path(__file__).resolve().parents[3] / "run.sh", launch)
            studio = root / "local/Studio"
            studio.mkdir(parents=True)
            (studio / "start.sh").touch(0o755)
            for name in ("local/GPUI", "Проверка с пробелами/GPUI"):
                kit = root / name
                for file in ("start.sh", "bin/daw-lab", "bin/daw-video", "host/dawlab-engine"):
                    path = kit / file
                    path.parent.mkdir(parents=True, exist_ok=True)
                    path.write_text("#!/bin/sh\nprintf '%s' \"$0\"\n")
                    path.chmod(0o755)
            for tool in ("render", "video"):
                py = root / f"tools/lab/music/{tool}.py"
                py.parent.mkdir(parents=True, exist_ok=True)
                py.write_text("import sys; print(sys.argv[1])")
            env = {"PATH": os.environ["PATH"], "HOME": tmp}
            def check(option):
                return subprocess.run([launch, option], env=env, capture_output=True,
                                      text=True, timeout=5)
            self.assertEqual(check("--gpui").stdout, str(root / "local/GPUI/start.sh"))
            env["RADOUR_GPUI"] = str(kit)
            self.assertEqual(check("--gpui").stdout, str(kit / "start.sh"))
            self.assertEqual(check("--video-export").stdout.strip(), str(kit))
            self.assertEqual(check("--music-wav").stdout.strip(), str(kit / "host"))
            (kit / "host/dawlab-engine").chmod(0o644)
            self.assertNotEqual(check("--video-export").returncode, 0)
            self.assertNotEqual(check("--music-wav").returncode, 0)
            env["RADOUR_GPUI"] = str(root / "absent")
            self.assertNotEqual(check("--gpui").returncode, 0)


if __name__ == "__main__":
    unittest.main()
