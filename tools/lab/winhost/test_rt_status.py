#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Build a single native unit with simulated scheduling and bus responses only."""
import errno
import json
import os
from pathlib import Path
import re
import subprocess as sp
import sys
import tempfile
import unittest
from unittest.mock import patch

import rt_status

HERE = Path(__file__).resolve().parent
WRAPPED = ("sched_getscheduler", "sched_getparam", "sched_setscheduler", "getrlimit", "setrlimit")


class Status(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        temp = tempfile.TemporaryDirectory()
        cls.addClassCleanup(temp.cleanup)
        cls.root = Path(temp.name)
        cls.exe = cls.root/"mock"
        sp.run(["g++", "-std=c++20", "-O2", "-Wall", "-Wextra", "-Werror", "-fvisibility=hidden",
                HERE/"src/wine-host/audio_thread.cc", HERE/"test_audio_thread.cc",
                *(f"-Wl,--wrap={symbol}" for symbol in WRAPPED), "-o", cls.exe], check=True)
        # Refuse to run if any call escaped replacement (including *rlimit64).
        nm = sp.check_output(["nm","-u",cls.exe], text=True)
        if re.search(r"\b(?:sched_|sd_bus_|[gs]etrlimit|prlimit)", nm):
            raise RuntimeError("unmocked scheduler, resource or bus access")

    def launch(self, scenario, mode="1"):
        env = {} if mode is None else {"DAWLAB_WINE_RT":mode}
        run = sp.run([self.exe, scenario], env=env, capture_output=True, text=True, timeout=5, check=True)
        self.assertNotIn("must not enter diagnostics", run.stderr)
        line, = run.stderr.splitlines()
        parsed = rt_status.parse("12:20:30 [Wine STDERR] " + line)
        self.assertGreater(parsed["boot_ns"], 0)
        self.assertGreater(parsed["unix_ns"], 0)
        if parsed["policy"] >= 0 and parsed["priority"] >= 0:
            # Preserve the old non-paired benchmark's extraction.
            self.assertRegex(line, r"DAW Lab DSP tid=\d+ source=(\w+) policy=(\d+) priority=(\d+)")
        row, = rt_status.compare([parsed])
        return row, list(map(int,run.stdout.split())), line

    def test_normal_mode_does_not_attempt_rt_or_lower_an_inherited_priority(self):
        for mode in ("0", None, "01"):
            row, trace, _ = self.launch("off", mode)
            self.assertEqual(trace, [0]*7)
            self.assertEqual(row["status"], "disabled")
            self.assertFalse(row["startup"]["rt"])
        row, trace, _ = self.launch("off_inherited", "0")
        self.assertEqual(trace, [0]*5 + [os.SCHED_RR,7])
        self.assertTrue(row["startup"]["rt"])
        self.assertEqual(row["status"], "disabled")

    def test_inheritance_direct_fifo_and_one_failed_follow(self):
        row, trace, _ = self.launch("inherited")
        self.assertEqual(trace, [0,0,0,1,0,2,7])
        self.assertEqual(row["status"], "inherited")
        for scenario, expected in (("fifo", [3,0,0,1,0,1,7]), ("follow", [2,0,0,1,0,1,5])):
            row, trace, _ = self.launch(scenario)
            self.assertEqual(trace, expected)
            self.assertEqual((row["source"],row["status"],row["priority"]), ("fifo","granted",5))

    def test_rtkit_grant_must_match_an_observation(self):
        row, trace, _ = self.launch("fallback")
        self.assertEqual(trace, [1,1,1,2,1,2,5])
        self.assertEqual((row["fifo_errno"],row["kit"],row["status"]), (errno.EPERM,"accepted","granted"))
        row, trace, _ = self.launch("low")
        self.assertEqual(trace, [0,1,1,2,1,2,2])
        self.assertEqual((row["source"],row["status"],row["priority"]), ("rtkit","granted",2))
        self.assertEqual(row["fifo"], "zero_rtprio")
        row, _, _ = self.launch("rtprio")
        self.assertEqual((row["fifo"],row["fifo_errno"],row["status"]), ("read_rtprio",errno.EIO,"granted"))
        row, _, _ = self.launch("empty_grant")
        self.assertEqual((row["source"],row["status"]), ("rtkit","unconfirmed"))
        self.assertFalse(row["startup"]["rt"])

    def test_denial_is_separate_from_missing_bus_and_bad_limits(self):
        row, trace, _ = self.launch("deny")
        self.assertEqual(trace, [1,1,1,2,1,0,0])
        self.assertEqual((row["fifo"],row["fifo_errno"]), ("set_fifo",errno.EPERM))
        self.assertEqual((row["kit"],row["kit_errno"],row["bus_error"],row["status"]),
                         ("make_realtime",errno.EIO,"denied","denied"))
        for case, stage, code, status in (
            ("no_bus","open_bus",errno.ENOENT,"unavailable"),
            ("timeout_setup","timeout_setup",errno.EINVAL,"failed"),
            ("service","max_priority",errno.EIO,"unavailable"),
            ("timeout","max_time",errno.ETIMEDOUT,"timeout"),
            ("zero_priority","invalid_limits",0,"limited"),
            ("rttime","read_rttime",errno.EINVAL,"failed"),
            ("zero_time","zero_rttime",0,"limited"),
            ("set_time","set_rttime",errno.EPERM,"denied"),
            ("reset","reset",errno.EACCES,"denied"),
        ):
            with self.subTest(case=case):
                row, trace, _ = self.launch(case)
                self.assertEqual(trace[4],0)
                self.assertEqual((row["kit"],row["kit_errno"],row["status"]), (stage,code,status))

    def test_read_failure_is_not_priority_zero(self):
        for case, field in (("param","priority"), ("query","policy"), ("inspect","policy")):
            row, trace, _ = self.launch(case)
            self.assertEqual((row[field],row[field+"_errno"]),(-1,errno.ESRCH))
            self.assertIsNone(row["startup"]["rt"])
            if case=="inspect":
                self.assertEqual(trace[:3], [0,0,0])
                self.assertEqual(row["fifo"], "read_policy")

    def test_transition_requires_unique_endpoints(self):
        row, _, _ = self.launch("rtkit")
        end = dict(pid=row["pid"], tid=row["tid"], module="dawlab-wine.exe.so",policy=0,priority=0)
        def change(rows, active):
            checkpoint = dict(active_dsp=active, started_unix_ns=row["unix_ns"]-1,
                              ended_unix_ns=row["unix_ns"]+1)
            return [r["change"] for r in rt_status.compare(rows,checkpoint=checkpoint)]
        self.assertEqual(change([row],[end]), ["lost"])
        self.assertEqual(change([row],[dict(end,policy=1,priority=4)]), ["retained"])
        self.assertEqual(change([dict(row,policy=0,priority=0)], [dict(end,policy=2,priority=5)]), ["gained"])
        self.assertEqual(change([dict(row,policy=0,priority=0)], [end]), ["ordinary"])
        self.assertEqual(change([row], [dict(end,priority=-1)]), ["unknown"])
        for bad in ([], [end,end], [dict(end,tid=0)], [dict(end,pid=0)], [dict(end,module="other")]):
            self.assertEqual(change([row],bad), ["unknown"])
        self.assertEqual(change([row,row], [end]), ["unknown","unknown"])
        self.assertEqual(change([dict(row,unix_ns=1), row], [end]), ["unknown","lost"])
        self.assertEqual(change([dict(row,unix_ns=row["unix_ns"]+2)], [end]), ["unknown"])
        result, = rt_status.compare([row], checkpoint=dict(active_dsp=[end]))
        self.assertEqual(result["change"], "unknown")

    def test_task_identity_from_fixture_only(self):
        task = self.root/"task"
        task.mkdir()
        (task/"stat").write_text("12 (audio-1) S " + "0 "*18 + "763 9 2")
        (task/"maps").write_text("123 r-xp 0 0 0 /dsp/dawlab-wine.exe.so\n")
        for name in ("audio", "audio-1", "audio-2048", "editor"):
            (task/"comm").write_text(name+"\n")
            self.assertEqual(rt_status.task_start(task), 763 if name != "editor" else None)
        (task/"comm").write_text("audio\n")
        (task/"maps").write_text("123 r-xp 0 0 0 /dsp/other.exe.so\n")
        self.assertIsNone(rt_status.task_start(task))

    def test_live_reader_refuses_reuse_or_a_disappearing_thread(self):
        # All reads are simulated, including the clock and task identity.
        row = dict(pid=4, tid=10, boot_ns=2_000_000_000)
        with patch.object(rt_status.time, "clock_gettime_ns", return_value=3_000_000_000), \
                patch.object(rt_status, "task_start") as start, \
                patch.object(os, "sysconf", return_value=100), \
                patch.object(os, "sched_getscheduler", return_value=2) as policy, \
                patch.object(os, "sched_getparam", return_value=os.sched_param(5)):
            start.return_value = 201
            self.assertIsNone(rt_status.live(row))
            policy.assert_not_called()
            start.side_effect = [100, 100, 100, 101, FileNotFoundError()]
            self.assertEqual(rt_status.live(row), dict(policy=2,priority=5))
            self.assertIsNone(rt_status.live(row))
            self.assertIsNone(rt_status.live(row))

    def test_offline_cli_and_legacy_log(self):
        _, _, line = self.launch("rtkit")
        row = rt_status.parse(line)
        log, snapshot = self.root/"log", self.root/"snapshot"
        log.write_text("unrelated\n[Wine STDERR] "+line+"\n")
        snapshot.write_text(json.dumps(dict(started_unix_ns=row["unix_ns"]-1,
                                            ended_unix_ns=row["unix_ns"]+1, active_dsp=[
            dict(pid=row["pid"],tid=row["tid"],module="dawlab-wine.exe.so",policy=0,priority=0)])))
        cmd = [sys.executable,"-B",HERE/"rt_status.py",log,"--checkpoint",snapshot]
        self.assertIn("RT утрачен", sp.check_output(cmd,text=True))
        result, = json.loads(sp.check_output([*cmd,"--json"]))
        self.assertEqual(result["change"],"lost")
        old = rt_status.parse("DAW Lab DSP tid=10 source=normal policy=0 priority=0")
        result, = rt_status.compare([old])
        self.assertEqual((result["status"], result["change"]), ("legacy","unknown"))
        with self.assertRaises(ValueError):
            rt_status.parse(line.rsplit(" ",1)[0])
        log.write_text(line.rsplit(" ",1)[0])
        error = sp.run(cmd, capture_output=True, text=True, timeout=5)
        self.assertEqual(error.returncode, 2)
        self.assertIn("запись DSP неполна", error.stderr)


if __name__ == "__main__":
    unittest.main()
