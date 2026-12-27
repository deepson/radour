#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Test queue isolation, admission and shutdown without Cargo, JACK or Wine."""
import fcntl
import os
from pathlib import Path
import subprocess as sp
import sys
import tempfile
import time
import unittest

SLOT = Path(__file__).with_name("team-slot.sh")


class Slots(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory(prefix="radour queue ")
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.env = {**{k: v for k, v in os.environ.items() if not k.startswith("RADOUR_TEAM_")},
                    "RADOUR_TEAM_DIR": tmp.name, "RADOUR_TEAM_DISK_MIB": "0",
                    "RADOUR_TEAM_RAM_MIB": "0", "RADOUR_TEAM_SMALL": "2",
                    "RADOUR_TEAM_TIMEOUT": "10"}

    def job(self, role, kind="small", *command):
        args = ["bash", str(SLOT), role, kind, "fixture", *(command or ["true"])]
        p = sp.Popen(args, env=self.env, stdout=sp.DEVNULL, stderr=sp.DEVNULL)
        self.addCleanup(p.wait, 15)
        return p

    def wait_for(self, path, text=""):
        end = time.monotonic() + 8
        while time.monotonic() < end:
            f = self.root / path
            if f.exists() and text in f.read_text():
                return
            time.sleep(.025)
        self.fail(f"timeout waiting for {path} {text}")

    def hold(self, role, kind):
        cmd = ("from pathlib import Path;import os,time;root=Path(os.environ['RADOUR_TEAM_DIR']);"
               f"(root/'{role}').touch()\n"
               f"while not (root/'{role}.done').exists():time.sleep(.02)")
        p = self.job(role, kind, sys.executable, "-c", cmd)
        self.addCleanup((self.root / (role + ".done")).touch)
        return p

    def test_capacity_identity_and_stop(self):
        a = self.hold("alpha", "small")
        b = self.hold("beta", "small")
        self.wait_for("alpha")
        self.wait_for("beta")
        self.assertEqual(self.job("alpha", "app").wait(5), 75)
        c = self.job("gamma")
        self.wait_for("resources/gamma.txt", "queue")
        self.assertEqual(self.job("delta", "app").wait(5), 0)
        (self.root / "STOP").touch()
        self.assertEqual(c.wait(5), 76)
        for role, p in (("alpha", a), ("beta", b)):
            (self.root / (role + ".done")).touch()
            self.assertEqual(p.wait(5), 0)
        history = (self.root / "resources/history.log").read_text()
        self.assertNotIn("gamma small fixture running-", history)
        self.assertEqual(history.count("exit-0"), 3)
        self.assertNotIn("RADOUR_TEAM_", history)

    def test_realtime_alone_and_release(self):
        with (self.root / "load.lock").open("a") as shared:
            fcntl.flock(shared, fcntl.LOCK_SH)
            audio = self.hold("audio", "rt")
            self.wait_for("resources/audio.txt", "waiting-")
            self.assertFalse((self.root / "audio").exists())
            fcntl.flock(shared, fcntl.LOCK_UN)
            self.wait_for("audio")
            with self.assertRaises(BlockingIOError):
                fcntl.flock(shared, fcntl.LOCK_SH | fcntl.LOCK_NB)
            other = self.job("small")
            self.wait_for("resources/small.txt", "waiting-")
            (self.root / "RELEASE").touch()
            self.assertEqual(other.wait(5), 76)
            (self.root / "audio.done").touch()
            self.assertEqual(audio.wait(5), 0)
            fcntl.flock(shared, fcntl.LOCK_EX | fcntl.LOCK_NB)

    def test_refusals_jobs_and_cleanup(self):
        self.assertEqual(self.job("../bad").wait(5), 64)
        self.assertEqual(self.job("check", "unlimited").wait(5), 64)
        self.env["RADOUR_TEAM_UNTIL"] = "1"
        self.assertEqual(self.job("desk").wait(5), 76)
        self.env.pop("RADOUR_TEAM_UNTIL")
        self.env["RADOUR_TEAM_DISK_MIB"] = "9999999999"
        self.assertEqual(self.job("desk").wait(5), 77)
        self.env["RADOUR_TEAM_DISK_MIB"] = "0"
        self.assertEqual(self.job("desk", "small", "bash", "-c", 'exit 37').wait(5), 37)
        self.assertEqual(self.job("desk", "small", "bash", "-c",
                                  'test "$CARGO_BUILD_JOBS-$RUST_TEST_THREADS-$CARGO_NET_OFFLINE" = 1-1-true').wait(5), 0)
        self.env["RADOUR_TEAM_TIMEOUT"] = "1"
        self.assertEqual(self.job("desk", "app", "sleep", "6").wait(5), 124)
        self.assertEqual(self.job("desk", "app", "bash", "-c",
                                  'test "$CARGO_BUILD_JOBS" = 2').wait(5), 0)


if __name__ == "__main__":
    unittest.main()
