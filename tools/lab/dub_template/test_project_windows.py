#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Wizard launch contract. Synthetic Windows metadata, installed scripts and an inert argv recorder."""
import json
import os
from pathlib import Path
import shutil
import subprocess as sp
import sys
import time
import unittest
from unittest.mock import patch

HERE = Path(__file__).resolve().parent
sys.path[:0] = [str(HERE), str(HERE.parent / "distribution")]
import new_project as wizard
import test_start_windows as startup

NAME = """--help '$(touch injected)' & Роль 1"""
RECORDER = b"""#!/usr/bin/python3 -IB
import json, os, sys
from pathlib import Path
target = Path(__file__).resolve().parents[2] / "calls"
with target.open("a") as out:
    print(json.dumps([sys.argv[1:],dict(os.environ)]), file=out)
"""


class Projects(unittest.TestCase):
    generated = True
    preference = startup.StartupChecks.preference
    confirm = startup.StartupChecks.confirm

    def setUp(self):
        startup.StartupChecks.setUp(self)
        c = self.case
        self.receiver.write_bytes(RECORDER)
        self.calls = c.root / "calls"
        self.project = c.base / NAME / (NAME + ".ardour")
        self.project.parent.mkdir()
        self.project.write_text("<Session/>")
        self.enterContext(patch.object(wizard, "BOX", c.root))
        self.enterContext(patch.dict(os.environ, self.env, clear=True))

    def received(self):
        deadline = time.monotonic() + 5
        while not self.calls.exists() or not self.calls.read_bytes().endswith(b"\n"):
            self.assertLess(time.monotonic(), deadline, "No launcher handoff")
            time.sleep(.025)
        argv, env = json.loads(self.calls.read_text())
        self.assertEqual(argv, [str(self.project)])
        self.assertFalse((self.case.root / "injected").exists())
        self.assertNotIn(startup.SKIP, env)
        return env

    def test_explicit_and_manual(self):
        record = self.confirm()
        saved = record.read_bytes()
        trace = startup.OpenTrace(self.files)
        try:
            wizard.open_with_windows(self.project)
            env = self.received()
            self.assertEqual(trace.sequence(), startup.RESUME[1:])
        finally:
            os.close(trace.fd)
        self.assertEqual(env["WINEPREFIX"], str(self.case.prefix))
        self.assertEqual(env[startup.ORIGINAL], str(self.case.data))
        for kind, path in json.loads(self.case.profile.read_bytes())["scan"].items():
            self.assertEqual(env["DAWLAB_WINDOWS_" + kind.upper()], path)
        self.assertEqual(saved, record.read_bytes())
        self.calls.unlink()
        sp.run([self.case.starter, self.project], env=self.env, cwd=self.case.root, timeout=5, check=True)
        self.assertNotIn(startup.ORIGINAL, self.received())

    def test_missing_stale_or_extra_record(self):
        with self.assertRaisesRegex(ValueError, "не сохранён"):
            wizard.open_with_windows(self.project)
        record = self.confirm()
        data = json.loads(record.read_bytes())
        for fields in ({"sha256": "0"*64}, {"argv": ["--version"]}, {"wine": "--help"}):
            record.write_text(json.dumps({**data, **fields}))
            with self.assertRaises(ValueError):
                wizard.open_with_windows(self.project)
            self.assertFalse(self.calls.exists())

    def test_no_extra_options_no_recursion_no_alias(self):
        self.confirm()
        c = self.case
        cmd = [c.tool, "--confirm-sha256", c.sha, "--open-project", self.project]
        for extra in (["--launch"], ["--resume-confirmed"], ["--dry-run"], ["--", "--version"],
                      ["--open-project", self.project], ["--version"]):
            self.assertNotEqual(sp.run(cmd + extra, capture_output=True, timeout=6).returncode, 0)
        for marker in (startup.SKIP, startup.ORIGINAL):
            with patch.dict(os.environ, {marker: str(c.data)}), self.assertRaises(ValueError):
                wizard.open_with_windows(self.project)
        copy = self.project.with_suffix(".old")
        self.project.rename(copy)
        self.project.symlink_to(copy)
        for path in (self.project, copy, Path("relative.ardour"), Path("--version")):
            with self.assertRaises(ValueError):
                wizard.open_with_windows(path)
        self.assertFalse(self.calls.exists())

    def test_revision_changed_after_preview(self):
        self.confirm()
        run = sp.run

        def swap(cmd, **kwargs):
            result = run(cmd, **kwargs)
            if "--status" in cmd:
                self.case.profile.write_bytes(self.case.profile.read_bytes() + b"\n")
                self.case.publish()
            return result
        with patch.object(sp, "run", side_effect=swap), self.assertRaisesRegex(ValueError, "изменилась"):
            wizard.open_with_windows(self.project)
        self.assertFalse(self.calls.exists())


def gtk_test():
    from gi.repository import GLib
    import gi
    gi.require_version("Gtk", "3.0")
    from gi.repository import Gtk
    case = Projects()
    case.setUp()
    try:
        # Keep the existing private display connection. Start with no record.
        case.project.unlink()
        case.project.parent.rmdir()
        seed = case.case.root / "share/dawlab/new-project"
        seed.mkdir()
        (seed / "empty.xml").write_text("<Session/>")
        with patch.object(wizard, "HERE", seed):
            win = wizard.window()
            _, grid, status, actions = win.get_child().get_children()
            buttons = {b.get_label(): b for b in actions.get_children()}

            def wait(predicate):
                deadline = time.monotonic() + 8
                while not predicate():
                    while GLib.MainContext.default().iteration(False):
                        pass
                    case.assertLess(time.monotonic(), deadline, status.get_text())
                    time.sleep(.02)

            grid.get_child_at(1, 0).set_text(NAME)
            grid.get_child_at(1, 1).set_filename(str(case.case.base))
            grid.get_child_at(1, 2).set_active(1)
            buttons["Создать проект"].clicked()
            windows = buttons["С Windows VST"]
            wait(windows.get_visible)
            windows.clicked()
            wait(actions.get_sensitive)
            case.assertIn("не сохранён", status.get_text())
            case.assertTrue(case.project.is_file())
            case.assertFalse(case.calls.exists())
            case.confirm()
            windows.clicked()
            wait(lambda: not win.get_visible())
            case.assertEqual(case.received()["WINEPREFIX"], str(case.case.prefix))
            print("PASS  GTK missing profile, retry after --remember, one session argument")
    finally:
        case.doCleanups()


def gui():
    args = ["bwrap", "--unshare-all", "--die-with-parent", "--new-session", "--clearenv",
            "--ro-bind", "/usr", "/usr", "--ro-bind", "/etc/fonts", "/etc/fonts",
            "--symlink", "usr/bin", "/bin", "--symlink", "usr/lib", "/lib", "--symlink", "usr/lib", "/lib64",
            "--dev", "/dev", "--proc", "/proc", "--tmpfs", "/tmp", "--tmpfs", "/run", "--dir", "/tmp/home",
            "--ro-bind", HERE.parent, "/src/tools/lab", "--chdir", "/tmp"]
    for tool in ("xvfb-run", "Xvfb"):
        args += ["--ro-bind", shutil.which(tool), "/xbin/" + tool]
    for key, value in dict(HOME="/tmp/home", PATH="/xbin:/usr/bin", LANG="C.UTF-8", NO_AT_BRIDGE="1",
                           GDK_BACKEND="x11", GSETTINGS_BACKEND="memory").items():
        args += ["--setenv", key, value]
    args += ["--", "xvfb-run", "-a", "-s", "-screen 0 1280x900x24 -nolisten tcp",
             "python3", "-IB", "/src/tools/lab/dub_template/test_project_windows.py", "--inside"]
    sp.run(args, check=True, timeout=50)


if __name__ == "__main__":
    if sys.argv[1:] == ["--inside"] and HERE == Path("/src/tools/lab/dub_template") and Path.cwd() == Path("/tmp"):
        gtk_test()
    elif sys.argv[1:] == ["--gtk"]:
        gui()
    else:
        unittest.main()
