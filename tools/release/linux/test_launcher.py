#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Exercise the actual launch paths without an audio server or GUI."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]


class Launcher(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.home = Path(temp.name)
        self.install = self.home / "Radour Test"
        self.kit = self.install / "GPUI"
        for d in ["bin", "host", "examples"]:
            (self.kit / d).mkdir(parents=True)
        shutil.copy2(ROOT / "run.sh", self.install)
        shutil.copy2(HERE / "start.sh", self.kit)
        (self.install / "RADOUR-VERSION").write_text("test")
        stub = self.kit / "bin/daw-lab"
        stub.write_text("#!/usr/bin/env python3\nimport sys,json\nprint(json.dumps(sys.argv[1:]))\n")
        stub.chmod(0o755)
        shutil.copy2(stub, self.kit / "host/dawlab-engine")
        self.launcher = self.home / "radour"
        self.launcher.symlink_to(self.install / "run.sh")
        self.env = dict(PATH=os.environ["PATH"], HOME=str(self.home))

    def launch(self, *args):
        return json.loads(subprocess.check_output([self.launcher, *args], env=self.env))

    def test_blank_live_session_and_version(self):
        self.assertEqual(self.launch("--version"), ["--version"])
        self.assertFalse((self.home / ".local").exists())
        args = self.launch()
        self.assertEqual(args, ["--samples", str(self.kit / "examples"), "--out",
                                str(self.home / ".local/share/radour/exports"), "--new", "Untitled"])
        self.assertEqual(self.launch("--gpui"), args)
        self.assertFalse((self.kit / "exports").exists())

    def test_user_location_and_project_drop(self):
        self.env["XDG_DATA_HOME"] = str(self.home / "user data")
        for session in ["Mix 1.ardour", "Сессия на русском.ardour"]:
            args = self.launch(session)
            self.assertEqual(args[-4:], [str(self.home / "user data/radour/exports"),
                                          "--ardour", session, "--live"])
        self.env["RADOUR_DATA_HOME"] = str(self.home / "data")
        self.assertEqual(self.launch("--new", "Record")[-3:],
                         [str(self.home / "data/exports"), "--new", "Record"])

    def test_no_gtk_fallback(self):
        result = subprocess.run([self.launcher, "--box"], env=self.env, capture_output=True)
        self.assertEqual(result.returncode, 2)
        self.assertFalse(result.stdout)
        self.assertIn(b"retired", result.stderr)


if __name__ == "__main__":
    unittest.main()
