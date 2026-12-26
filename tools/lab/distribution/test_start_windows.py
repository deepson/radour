#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Exercise real Studio startup scripts against synthetic profiles and an argv/env recorder."""
import argparse
import ctypes
import fcntl
import json
import os
from pathlib import Path
import re
import select
import stat
import struct
import subprocess
import sys
import tempfile
import time
import unittest
from unittest.mock import patch

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import assemble
import test_launch_windows as fixture

WORK = None
STUDIO = None
SKIP = "DAWLAB_WINDOWS_RESUME_SKIP"
ORIGINAL = "DAWLAB_WINDOWS_DATA_HOME"
DIRECT = ["start", "receiver"]
ORDINARY = ["start", "remember", "start", "receiver"]
RESUME = ["start", "remember", "launch", "status", "launch", "status", "start", "receiver"]
LATE_LOCK = RESUME[:5] + DIRECT
RECEIVER = b"""#!/usr/bin/python3 -IB
import json, os, sys
print(json.dumps({"pid": os.getpid(), "argv": sys.argv, "env": dict(os.environ)}))
sys.exit(int(os.environ.get("TEST_RECEIVER_EXIT", "0")))
"""


class OpenTrace:
    """Observe only our five temporary files. No system tracing or shell hooks."""

    def __init__(self, names):
        libc = ctypes.CDLL(None, use_errno=True)
        self.fd = libc.inotify_init1(os.O_CLOEXEC | os.O_NONBLOCK)
        if self.fd < 0:
            raise OSError(ctypes.get_errno(), "inotify_init1")
        self.labels, self.seen = {}, []
        try:
            for label, script in names.items():
                wd = libc.inotify_add_watch(self.fd, os.fsencode(script), 0x20)  # IN_OPEN
                if wd < 0:
                    raise OSError(ctypes.get_errno(), "inotify_add_watch", str(script))
                self.labels[wd] = label
        except BaseException:
            os.close(self.fd)
            raise

    def sequence(self):
        while True:
            try:
                packet = os.read(self.fd, 65536)
            except BlockingIOError:
                return self.seen
            pos = 0
            while pos < len(packet):
                wd, mask, _, size = struct.unpack_from("iIII", packet, pos)
                pos += 16 + size
                if mask != 0x20 or wd not in self.labels:
                    raise AssertionError(f"Unexpected inotify event {mask:#x}")
                # Kernel shebang handling and the interpreter can open one
                # script more than once. Keep every transition between scripts.
                label = self.labels[wd]
                if not self.seen or self.seen[-1] != label:
                    self.seen.append(label)

    def interrupt_confirmation(self, proc, lock):
        # The dry run must already have released its shared lock. Take the
        # writer lock when the second launcher opens, before Python validates
        # current.json again. Never accept a missed injection as coverage.
        deadline = time.monotonic() + 5
        while proc.poll() is None and time.monotonic() < deadline:
            if select.select([self.fd], [], [], 0.05)[0] and self.sequence() == RESUME[:5]:
                fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
                return
        raise AssertionError(f"Missed the second launch: {self.sequence()}")


def installed(path):
    info = path.lstat()
    if not stat.S_ISREG(info.st_mode) or not os.access(path, os.X_OK):
        raise ValueError(f"Expected executable file {path}")
    return path.read_bytes()


class StartupChecks:
    def setUp(self):
        case = self.case = fixture.StudioTests()
        self.addCleanup(case.doCleanups)
        create_temp = tempfile.TemporaryDirectory
        with patch.object(tempfile, "TemporaryDirectory",
                          side_effect=lambda: create_temp(dir=WORK, prefix="Тест запуска ")):
            case.setUp()
        # The controller is mocked while creating the synthetic VST2/VST3
        # wrappers. The installed read-only status helper runs unmodified.
        with patch.object(subprocess, "Popen", side_effect=AssertionError("unexpected setup program")):
            case.revision()
        case.starter.rename(case.base / "unused-example")
        self.remember = case.lib / "dawlab-remember-windows"
        fixture.put(self.remember, (HERE / "remember_windows.py").read_bytes(), True)
        version = "9.8.43"
        if self.generated:
            if STUDIO:
                packed = installed(STUDIO / "start.sh")
                version, = re.findall(rb'exec "\$ARDOUR_DLL_PATH/ardour-(9(?:\.\d+)+)" "\$@"', packed)
                version = version.decode("ascii")
            stage = assemble.Stage(case.root)
            assemble.launchers(stage, version)
            stage.finish_links()
            if STUDIO:
                # Match bytes first. Never execute, mount or copy any binary
                # or environment from the installed application.
                self.assertEqual((STUDIO / "bin/ardour9").readlink(), Path("../start.sh"))
                for target in (case.starter, self.remember, case.tool, case.helper):
                    source = STUDIO / target.relative_to(case.root)
                    data = installed(source)
                    self.assertEqual(data, target.read_bytes(), str(source))
                    target.write_bytes(data)
        else:
            fixture.put(case.starter, (HERE.parent / "start.sh").read_bytes(), True)
        self.receiver = case.lib / ("ardour-" + version)
        fixture.put(self.receiver, RECEIVER, True)
        self.files = dict(start=case.starter, receiver=self.receiver, remember=self.remember,
                          launch=case.tool, status=case.helper)
        self.env = {k: case.env[k] for k in ("HOME", "XDG_DATA_HOME", "XDG_CONFIG_HOME",
                                             "XDG_CACHE_HOME", "XDG_RUNTIME_DIR")}
        self.env.update(PATH="/usr/bin:/bin", LC_ALL="C.UTF-8", TMPDIR=str(case.base),
                        LXVST_PATH=str(case.base / "Свои VST2"), VST3_PATH=str(case.base / "Свои VST3"))
        (case.config / "dawlab9").chmod(0o700)

    def preference(self, *args):
        process = subprocess.run([self.remember, *args], env=self.env, cwd=self.case.base,
                                 stdin=subprocess.DEVNULL, capture_output=True, timeout=10)
        self.assertEqual(process.returncode, 0, (process.stdout, process.stderr))
        reply = json.loads(process.stdout)
        self.assertTrue(reply["ok"])
        return reply

    def confirm(self):
        c = self.case
        reply = self.preference("--remember", "--wine", c.wine, "--prefix", c.prefix,
                                "--confirm-sha256", c.sha)
        self.assertTrue(reply["remembered"] and reply["valid"] and reply["plugins"] == 2)
        self.assertEqual(reply["profile"], str(c.folder))
        record, = (c.config / "dawlab9").glob("windows-resume-*.json")
        self.assertEqual(stat.S_IMODE(record.stat().st_mode), 0o600)
        return record

    def boot(self, expected, *args, extra=None, warning=False, entry=None, lock=None, code=0):
        c = self.case
        before = fixture.snapshot(c.base)
        trace = OpenTrace(self.files)
        try:
            with subprocess.Popen([entry or c.starter, *args], env={**self.env, **(extra or {})},
                                  cwd=c.base, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                                  stderr=subprocess.PIPE) as proc:
                try:
                    if lock is not None:
                        trace.interrupt_confirmation(proc, lock)
                    output, errors = proc.communicate(timeout=10)
                except BaseException as exc:
                    proc.kill()
                    proc.communicate()
                    if isinstance(exc, subprocess.TimeoutExpired):
                        self.fail("Startup timed out, possible resume recursion")
                    raise
            self.assertEqual(proc.returncode, code, (output, errors))
            self.assertEqual(trace.sequence(), expected)
        finally:
            os.close(trace.fd)
        # One JSON object, one final receiver, same exec chain and exact argv.
        launch = json.loads(output)
        self.assertEqual(launch["pid"], proc.pid)
        self.assertEqual(launch["argv"], [str(self.receiver), *args])
        if warning:
            issue = json.loads(errors)
            self.assertFalse(issue["ok"] or issue["valid"])
            self.assertEqual(issue["action"], "resume")
            self.assertTrue(issue["error"])
            if lock is not None:
                self.assertIn("синхронизация профиля", issue["error"])
        else:
            self.assertEqual(errors, b"")
        self.assertEqual(fixture.snapshot(c.base), before)
        env = launch["env"]
        self.assertNotIn(SKIP, env)
        for key in ("HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_RUNTIME_DIR"):
            self.assertEqual(env[key], self.env[key])
        self.assertEqual(env["ARDOUR_SELF"], str(c.starter))
        self.assertEqual(env["ARDOUR_DATA_PATH"], str(c.root / "share/ardour9"))
        self.assertEqual(env["ARDOUR_CONFIG_PATH"], str(c.root / "etc/ardour9"))
        for key in ("ARDOUR_DLL_PATH", "SUIL_MODULE_DIR", "LD_LIBRARY_PATH"):
            self.assertEqual(env[key], str(c.lib))
        if expected == RESUME:
            self.assertEqual(env["XDG_DATA_HOME"], str(c.data))
            self.assertEqual(env[ORIGINAL], str(c.data))
            self.assertEqual(env["WINEPREFIX"], str(c.prefix))
            self.assertEqual(env["WINELOADER"], str(c.wine))
            self.assertEqual(env["WINESERVER"], str(c.wine.with_name("wineserver")))
            for kind, key in (("vst2", "LXVST_PATH"), ("vst3", "VST3_PATH")):
                path = json.loads(c.profile.read_bytes())["scan"][kind]
                self.assertEqual(env["DAWLAB_WINDOWS_" + kind.upper()], path)
                self.assertEqual(env[key], path + ":" + self.env[key])
        else:
            self.assertEqual(env["XDG_DATA_HOME"], self.env["XDG_DATA_HOME"])
            for key in ("LXVST_PATH", "VST3_PATH"):
                self.assertEqual(env[key], self.env[key])
            for key in (ORIGINAL, "DAWLAB_WINDOWS_VST2", "DAWLAB_WINDOWS_VST3",
                        "WINEPREFIX", "WINELOADER", "WINESERVER"):
                self.assertNotIn(key, env)

    def test_normal_remember_resume_forget(self):
        self.boot(ORDINARY)
        record = self.confirm()
        self.boot(RESUME)
        if self.generated:
            self.boot(RESUME, entry=self.case.root / "bin/ardour9")
        self.assertTrue(self.preference("--forget")["changed"])
        self.assertFalse(record.exists())
        self.boot(ORDINARY)

    def test_arguments_and_single_launch_skip(self):
        self.confirm()
        path = str(self.case.base / "Серия 3 [a] * $HOME 'дубль'.ardour")
        self.boot(DIRECT, path)
        self.boot(DIRECT, "--", path, "")
        self.boot(DIRECT, extra={SKIP: "1"})
        self.boot(RESUME)

    def test_late_writer_and_no_retry_after_exec(self):
        self.confirm()
        c = self.case
        lock = os.open(c.pointer.parent, os.O_RDONLY | os.O_DIRECTORY)
        try:
            self.boot(LATE_LOCK, warning=True, lock=lock)
            self.boot(DIRECT, extra={SKIP: "1"})
            # The same busy revision must still block explicit --launch.
            proc = subprocess.run([c.tool, *c.confirm], cwd=c.base, env=self.env,
                                  stdin=subprocess.DEVNULL, capture_output=True, timeout=10)
            self.assertEqual(proc.returncode, 1)
            reply = json.loads(proc.stdout)
            self.assertFalse(reply["ok"] or reply["dry_run"])
            self.assertIn("синхронизация профиля", reply["error"])
        finally:
            os.close(lock)
        self.boot(RESUME, extra={"TEST_RECEIVER_EXIT": "37"}, code=37)

    def test_profile_disappeared_or_incomplete(self):
        self.confirm()
        c = self.case
        wrapper = c.folder / "home/.vst/yabridge/Keys.so"
        wrapper.rename(c.base / "withheld-wrapper")
        self.boot(["start", "remember", "launch", "status", "start", "receiver"], warning=True)
        c.pointer.rename(c.base / "withheld-pointer")
        self.boot(["start", "remember", "launch", "start", "receiver"], warning=True)
        self.boot(DIRECT, "Проект с пробелами.ardour")

    def test_unreadable_selection_and_busy_configuration(self):
        record = self.confirm()
        lock = os.open(record.parent, os.O_RDONLY | os.O_DIRECTORY)
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            self.boot(ORDINARY, warning=True)
        finally:
            os.close(lock)
        record.write_bytes(b"{broken")
        self.boot(ORDINARY, warning=True)
        self.boot(DIRECT, extra={SKIP: "1"})
        self.assertTrue(self.preference("--forget")["changed"])
        self.boot(ORDINARY)


class GitStart(StartupChecks, unittest.TestCase):
    generated = False


class PackagedStart(StartupChecks, unittest.TestCase):
    generated = True


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    cli.add_argument("--work", type=Path, help="existing temporary directory")
    cli.add_argument("--studio", type=Path, help="also match the four packaged scripts against this checkout")
    args = cli.parse_args()
    WORK = args.work.resolve(strict=True) if args.work else None
    STUDIO = args.studio.resolve(strict=True) if args.studio else None
    unittest.main(argv=[__file__], verbosity=2)
