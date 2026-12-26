#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Temporary Studio installations, synthetic profiles and a recording start.sh."""
from contextlib import redirect_stdout
import fcntl
import hashlib
import io
import json
import os
from pathlib import Path
import stat
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import remember_windows as helper


# Use a bounded recursion counter even if a future regression breaks the guard.
START = b"""#!/bin/bash
set -eu
base="${0%/start.sh}"
export TEST_STARTS=$(("${TEST_STARTS:-0}" + 1))
if (( TEST_STARTS > 2 )); then exit 90; fi
if [[ $# -eq 0 && -z ${DAWLAB_WINDOWS_DATA_HOME:-} && -z ${DAWLAB_WINDOWS_RESUME_SKIP:-} ]]; then
    exec "$base/lib/ardour9/dawlab-remember-windows" --resume
fi
unset DAWLAB_WINDOWS_RESUME_SKIP
exec /usr/bin/python3 -IB -c 'import json,os,sys; print(json.dumps([os.getpid(),sys.argv[1:],dict(os.environ)]))' "$@"
"""

LAUNCH = b'''#!/usr/bin/python3 -IB
import hashlib, json, os, sys
from pathlib import Path
root = Path(__file__).resolve().parents[2]
state = json.loads((root / "mock.json").read_text())
data = Path(os.environ["XDG_DATA_HOME"])
wine, prefix = state["wine"], state["prefix"]
assert sys.argv[1:5] == ["--wine", wine, "--prefix", prefix]
key = hashlib.sha256(b"\\0".join(map(os.fsencode, (root, prefix, wine)))).hexdigest()
base = data / "dawlab9/windows/scan" / key
profile = base / ("rev-" + "0"*32)
changes = {"DAWLAB_WINDOWS_DATA_HOME":str(data), "XDG_DATA_HOME":str(data),
           "WINEPREFIX":prefix}
if sys.argv[5:] == ["--dry-run"]:
    assert "WINEPREFIX" not in os.environ and "DISPLAY" not in os.environ
    result = {"schema":1, "ok":True, "dry_run":True, "root":str(root),
              "prefix":prefix, "wine":wine, "plugins":2, "profile":str(profile),
              "active_file":str(base / "current.json"), "sha256":state["sha256"],
              "environment":changes, "start":str(root / "start.sh"), "resume_fallback":True}
    result.update(state.get("reply", {}))
    print(json.dumps(result))
    sys.exit(state.get("exit", 0))
assert sys.argv[5:] == ["--resume-confirmed", "--confirm-sha256", state["sha256"]]
assert "DAWLAB_WINDOWS_RESUME_SKIP" not in os.environ
start = str(root / "start.sh")
os.execve(start, [start], {**os.environ, **changes, "TEST_LAUNCHED":"yes"})
'''


def install(path, content):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(content)
    path.chmod(0o700)


class RememberTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.base = Path(temp.name).resolve()
        self.home = self.base / "Home"
        self.data = self.base / "Original Data"
        self.config = self.home / "Settings"
        self.env = {"HOME": str(self.home), "XDG_DATA_HOME": str(self.data),
                    "XDG_CONFIG_HOME": str(self.config), "PATH": "/usr/bin:/bin",
                    "WINEPREFIX": "/unrelated", "DISPLAY": ":77", "LANG": "C.UTF-8"}
        self.state = {"wine": str(self.base / "Custom Wine/bin/wine"),
                      "prefix": str(self.base / "Prefix A"), "sha256": "a" * 64}
        self.root = self.base / "Studio One"
        self.tool = self.setup_studio(self.root)
        self.starter = self.root / "start.sh"
        self.launcher = self.tool.with_name("dawlab-launch-windows")
        key = hashlib.sha256(os.fsencode(self.root)).hexdigest()
        self.record = self.config / "dawlab9" / f"windows-resume-{key}.json"

    def setup_studio(self, root):
        tool = root / "lib/ardour9/dawlab-remember-windows"
        install(tool, Path(helper.__file__).read_bytes())
        install(tool.with_name("dawlab-launch-windows"), LAUNCH)
        install(root / "start.sh", START)
        (root / "mock.json").write_text(json.dumps(self.state))
        return tool

    def change(self, **updates):
        self.state.update(updates)
        (self.root / "mock.json").write_text(json.dumps(self.state))

    def remember(self):
        return ["--remember", "--wine", self.state["wine"], "--prefix", self.state["prefix"],
                "--confirm-sha256", self.state["sha256"]]

    def invoke(self, *args, tool=None, code=0):
        proc = subprocess.run([tool or self.tool, *args], env=self.env, cwd=self.base,
                              capture_output=True, timeout=8)
        self.assertEqual(proc.returncode, code, (proc.stderr, proc.stdout))
        reply = json.loads(proc.stdout)
        self.assertEqual(reply["schema"], 1)
        self.assertIs(reply["ok"], code == 0)
        return reply

    def boot(self, *args):
        with subprocess.Popen([self.starter, *args], env=self.env, cwd=self.base,
                              stdout=subprocess.PIPE, stderr=subprocess.PIPE) as proc:
            out, err = proc.communicate(timeout=8)
            self.assertEqual(proc.returncode, 0, (out, err))
            pid, passed, env = json.loads(out)
            self.assertEqual(pid, proc.pid)
            self.assertEqual(passed, list(args))
            self.assertNotIn(helper.SKIP, env)
            self.assertEqual(env["TEST_STARTS"], "1" if args else "2")
            return env, err

    def test_absence_and_forget_are_read_only_when_disabled(self):
        self.assertFalse(self.invoke("--status")["remembered"])
        self.assertFalse(self.invoke("--forget")["changed"])
        env, error = self.boot()
        self.assertFalse(error)
        self.assertNotIn("TEST_LAUNCHED", env)
        self.assertFalse(self.config.exists())

    def test_gtk_remember_status_resume_forget(self):
        self.record.parent.mkdir(parents=True)
        other = self.record.parent / "config"
        other.write_bytes(b"untouched")
        self.env[helper.ORIGINAL] = str(self.data)
        self.env["XDG_DATA_HOME"] = str(self.base / "private data")
        saved = self.invoke(*self.remember())
        self.assertEqual(saved, {**self.invoke("--status"), "action": "remember"})
        self.assertTrue(saved["valid"] and saved["remembered"])
        self.assertTrue(saved["profile"].startswith(str(self.data) + "/dawlab9/"))
        self.assertEqual(stat.S_IMODE(self.record.stat().st_mode), 0o600)
        self.assertEqual(json.loads(self.record.read_bytes()),
                         {"schema": 1, "root": str(self.root), **self.state})
        del self.env[helper.ORIGINAL]
        self.env["XDG_DATA_HOME"] = str(self.data)
        env, error = self.boot()
        self.assertFalse(error)
        self.assertEqual(env["TEST_LAUNCHED"], "yes")
        self.assertEqual(env["WINEPREFIX"], self.state["prefix"])
        self.assertEqual(env["XDG_CONFIG_HOME"], str(self.config))
        self.assertEqual(env[helper.ORIGINAL], str(self.data))
        env, _ = self.boot("session.ardour")
        self.assertNotIn("TEST_LAUNCHED", env)
        self.assertTrue(self.invoke("--forget")["changed"])
        self.assertFalse(self.record.exists())
        self.assertEqual(other.read_bytes(), b"untouched")

    def test_two_installations_and_xdg_defaults(self):
        for key in ("XDG_CONFIG_HOME", "XDG_DATA_HOME"):
            self.env.pop(key)
        second = self.setup_studio(self.base / "Studio Two")
        self.invoke(*self.remember())
        self.assertFalse(self.invoke("--status", tool=second)["remembered"])
        self.invoke(*self.remember(), tool=second)
        self.assertEqual(len(list((self.home / ".config/dawlab9").glob("*.json"))), 2)
        self.invoke("--forget", tool=second)
        self.assertTrue(self.invoke("--status")["valid"])

    def test_stale_record_normal_boot_and_no_silent_repin(self):
        self.invoke(*self.remember())
        saved = self.record.read_bytes()
        self.change(sha256="b" * 64)
        reply = self.invoke("--status", code=1)
        self.assertTrue(reply["remembered"])
        self.assertFalse(reply["valid"])
        env, error = self.boot()
        self.assertFalse(json.loads(error)["ok"])
        self.assertNotIn("TEST_LAUNCHED", env)
        self.assertEqual(saved, self.record.read_bytes())
        self.assertEqual(self.invoke(*self.remember())["sha256"], "b" * 64)
        self.assertIn("TEST_LAUNCHED", self.boot()[0])

    def test_failed_first_confirmation_does_not_create_config(self):
        args = self.remember()
        args[-1] = "f" * 64
        self.invoke(*args, code=1)
        self.assertFalse(self.config.exists())

    def test_older_launcher_still_allows_normal_boot(self):
        self.invoke(*self.remember())
        saved = self.record.read_bytes()
        self.change(reply={"resume_fallback": None})
        env, error = self.boot()
        self.assertIn("Обновите", json.loads(error)["error"])
        self.assertNotIn("TEST_LAUNCHED", env)
        self.assertEqual(self.record.read_bytes(), saved)

    def test_fail_closed_on_mismatched_reply_or_older_helper(self):
        self.invoke(*self.remember())
        saved = self.record.read_bytes()
        for change in ({"ok": False}, {"schema": True}, {"dry_run": False}, {"environment": {}},
                       {"start": "/untrusted"}, {"profile": "/elsewhere"}, {"sha256": "b"*64},
                       {"root": "/other"}, {"prefix": "/wrong"}, {"wine": "/wrong"}):
            self.change(reply=change)
            self.invoke(*self.remember(), code=1)
            self.assertEqual(saved, self.record.read_bytes())
        self.change(reply={}, exit=1)
        self.invoke(*self.remember(), code=1)
        self.assertEqual(saved, self.record.read_bytes())

    def test_not_a_command_runner_or_second_entry_point(self):
        for args in ([], ["--status", "--forget"], ["--resume", "--launch"],
                     ["--remember"], ["--forget", "--wine", "/tmp"],
                     [*self.remember(), "--", "/bin/false"], [*self.remember()[:-1], "bad"]):
            self.invoke(*args, code=1)
        for key in (helper.SKIP, helper.ORIGINAL):
            self.env[key] = "set"
            self.invoke("--resume", code=1)
            del self.env[key]
        self.assertFalse(self.record.exists())

    def test_untrusted_record_never_selects_executable(self):
        self.invoke(*self.remember())
        data = json.loads(self.record.read_bytes())
        for fields in ({"root": "/wrong"}, {"launcher": "/wrong"}, {"wine": "wine"},
                       {"prefix": "/a/../b"}, {"sha256": []}, {"schema": True}):
            self.record.write_text(json.dumps({**data, **fields}))
            self.invoke("--status", code=1)
        self.record.write_text('{"schema":1,"schema":1}')
        self.assertIn("Повторный", self.invoke("--status", code=1)["error"])
        self.assertNotIn("TEST_LAUNCHED", self.boot()[0])
        self.assertTrue(self.invoke("--forget")["changed"])

    def test_links_permissions_and_unsafe_launcher(self):
        self.invoke(*self.remember())
        original = self.record.with_suffix(".old")
        self.record.rename(original)
        self.record.symlink_to(original)
        for args in (["--status"], ["--forget"], self.remember()):
            self.invoke(*args, code=1)
        self.assertTrue(original.is_file())
        self.record.unlink()
        original.rename(self.record)
        self.record.chmod(0o644)
        self.invoke("--status", code=1)
        self.record.chmod(0o600)
        self.launcher.rename(self.base / "other")
        self.launcher.symlink_to(self.base / "other")
        self.invoke(*self.remember(), code=1)
        self.assertNotIn("TEST_LAUNCHED", self.boot()[0])

    def test_installed_contract_with_synthetic_vst_revision(self):
        # Use the actual installed launch/status programs and a fake controller
        # and Studio. A pre-be696d9 launcher must never enable recursive resume.
        import test_launch_windows as studio
        case = studio.StudioTests()
        self.addCleanup(case.doCleanups)
        case.setUp()
        case.revision()
        tool = case.lib / "dawlab-remember-windows"
        install(tool, Path(helper.__file__).read_bytes())
        install(case.starter, START)
        self.starter = case.starter
        self.env = case.env.copy()
        confirm = ["--remember", "--wine", case.wine, "--prefix", case.prefix,
                   "--confirm-sha256", case.sha]
        if b"DAWLAB_WINDOWS_DATA_HOME" not in case.tool.read_bytes():
            reply = self.invoke(*confirm, tool=tool, code=1)
            self.assertIn("несовместимый", reply["error"])
            return
        scanner = Path(studio.__file__).with_name("scan_windows.py")
        if scanner.is_file():
            installed = case.lib / "dawlab-scan-windows"
            install(installed, scanner.read_bytes())
            scan = self.invoke(tool=installed)
            self.assertTrue(scan["dry_run"])
            self.assertEqual(scan["sha256"], case.sha)
        self.env[helper.ORIGINAL] = str(case.data)
        self.env["XDG_DATA_HOME"] = str(case.folder / "data")
        reply = self.invoke(*confirm, tool=tool)
        self.assertEqual(reply["profile"], str(case.folder))
        self.assertEqual(reply["plugins"], 2)
        self.assertTrue(self.invoke("--status", tool=tool)["valid"])
        self.env = case.env.copy()
        env, error = self.boot()
        self.assertFalse(error)
        self.assertEqual(env[helper.ORIGINAL], str(case.data))
        self.assertEqual(env["XDG_DATA_HOME"], str(case.data))
        self.assertEqual(env["WINEPREFIX"], str(case.prefix))
        self.assertEqual(env["WINELOADER"], str(case.wine))
        self.assertEqual(env["XDG_CONFIG_HOME"], str(case.config))
        case.pointer.rename(case.base / "old.json")
        env, error = self.boot()
        self.assertFalse(json.loads(error)["ok"])
        self.assertNotIn(helper.ORIGINAL, env)
        self.assertTrue(self.invoke("--forget", tool=tool)["changed"])

    def test_directory_fsync_warning_after_commit(self):
        real = os.fsync

        def sync(fd):
            if stat.S_ISDIR(os.fstat(fd).st_mode):
                raise OSError("test directory flush")
            return real(fd)

        with patch.object(helper, "__file__", str(self.tool)), patch.dict(os.environ, self.env, clear=True), \
                patch.object(os, "fsync", side_effect=sync), redirect_stdout(io.StringIO()) as out:
            self.assertEqual(helper.main(self.remember()), 0)
            self.assertIn("warning", json.loads(out.getvalue()))
        self.assertTrue(self.invoke("--status")["valid"])

    def test_lock_and_failed_replace_preserve_prior_record(self):
        self.invoke(*self.remember())
        previous = self.record.read_bytes()
        fd = os.open(self.record.parent, os.O_DIRECTORY | os.O_RDONLY)
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
            self.invoke("--forget", code=1)
            self.assertNotIn("TEST_LAUNCHED", self.boot()[0])
        finally:
            os.close(fd)
        self.change(sha256="c" * 64)
        with patch.object(helper, "__file__", str(self.tool)), patch.dict(os.environ, self.env, clear=True), \
                patch.object(os, "replace", side_effect=OSError("test replace")) as replace, \
                redirect_stdout(io.StringIO()):
            self.assertEqual(helper.main(self.remember()), 1)
            replace.assert_called_once()
        self.assertEqual(previous, self.record.read_bytes())
        self.assertEqual(list(self.record.parent.iterdir()), [self.record])


if __name__ == "__main__":
    unittest.main()
