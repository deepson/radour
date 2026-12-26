# SPDX-License-Identifier: GPL-3.0-or-later
"""Only our disposable children and synthetic byte fixtures. No process discovery."""
from contextlib import contextmanager, redirect_stdout
import io
import json
import os
import subprocess
import sys
import unittest
from unittest.mock import patch

if __package__:
    from . import rt_trace as trace
else:
    import rt_trace as trace


CHILD = """
import sys, threading, time
stop = threading.Event()
thread = threading.Thread(target=stop.wait)
thread.start()
print("ready", flush=True)
for command in sys.stdin:
    if command.strip() == "busy":
        time.sleep(0.005)
        end = time.process_time_ns() + 30_000_000
        while time.process_time_ns() < end:
            pass
    if command.strip() == "retire":
        stop.set()
        thread.join()
        time.sleep(0.005)
    print("ok", flush=True)
stop.set()
thread.join()
"""


@contextmanager
def child():
    with subprocess.Popen([sys.executable, "-I", "-S", "-c", CHILD, "private-fixture-marker"],
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          text=True, env={"FIXTURE": "private-fixture-marker"}) as proc:
        try:
            if proc.stdout.readline() != "ready\n":
                raise RuntimeError("child did not start")
            yield proc
        finally:
            proc.stdin.close()
            proc.wait(timeout=5)


def command(proc, line):
    proc.stdin.write(line + "\n")
    proc.stdin.flush()
    if proc.stdout.readline() != "ok\n":
        raise RuntimeError("child did not answer")


def collect(proc, slots=("voice=w",), **kwargs):
    return trace.collect([f"w={proc.pid}"], slots, interval_ms=50, **kwargs)


class InputTests(unittest.TestCase):
    def test_bad_assignments_fail_before_any_process_lookup(self):
        for workers, slots in [
            ([], []), (["w=4"], []), (["w=0"], ["a=w"]), (["x=-1"], ["a=x"]),
            (["x=01"], ["a=x"]), (["x=2147483648"], ["a=x"]), (["w=/proc"], ["a=w"]),
            (["w=4@"], ["a=w"]), (["w=4@-1"], ["a=w"]), (["a=1", "b=1"], ["s=a", "t=b"]),
            (["w=1", "w=2"], ["a=w"]), (["w=1"], ["a=w", "a=w"]), (["w=1"], ["a=x"]),
            (["w=1", "b=2"], ["a=w"]), (["w=1"], ["../s=w"]), (["w=1"], ["s=w\n"]),
            (["/path=1"], ["s=/path"]), (["w=1"], ["s=w"] * 4097),
        ]:
            with self.subTest(workers=workers), self.assertRaises(ValueError):
                trace.parse_targets(workers, slots)

    def test_root_and_bad_sampling_bounds_refused(self):
        with patch.object(trace, "Worker") as worker:
            with patch.object(os, "getuid", return_value=0), self.assertRaises(trace.Unavailable):
                trace.collect(["w=1"], ["a=w"])
            with patch.object(os, "getuid", return_value=42), patch.object(os, "geteuid", return_value=42):
                for n, ms in [(1, 1000), (10001, 50), (2, 0), (2, 60001)]:
                    with self.assertRaises(ValueError):
                        trace.collect(["w=1"], ["a=w"], n, ms)
            worker.assert_not_called()

    def test_stat_discards_non_utf8_comm_and_children_cpu(self):
        fields = [b"0"] * 39
        fields[0] = b"S"
        for field, value in [(14, 17), (15, 8), (16, 999), (17, 888), (19, -2),
                             (22, 1111), (40, 72), (41, 1)]:
            fields[field - 3] = str(value).encode()
        raw = b"76 (hidden ) \xff\n) " + b" ".join(fields)
        with patch.object(trace, "read", return_value=raw):
            self.assertEqual(trace.stat(None, 76), (1111, 25, (1, 72, -2)))
        with patch.object(trace, "read", return_value=raw.replace(b") S ", b") Z ")):
            with self.assertRaisesRegex(trace.Unavailable, "exited"):
                trace.stat(None, 76)

    def test_time_aligned_peak_does_not_add_peaks(self):
        # Real workers are exercised separately. These values deliberately peak
        # on different ticks and must not contribute 80 + 90 to the summary.
        class Stub:
            errors = set()
            stopped = False

            def __init__(self, pid, *args):
                self.values = iter([80, 10] if pid == 10 else [20, 90])

            def sample(self):
                return next(self.values)

            def report(self):
                return dict(cpu_ticks=7, voluntary=1, involuntary=2)

        with patch.object(trace, "Worker", Stub), patch.object(trace.time, "sleep"), \
                patch.object(os, "getuid", return_value=42), patch.object(os, "geteuid", return_value=42):
            result = trace.collect(["a=10", "b=20"], ["s=a", "t=b"])
        self.assertEqual(result["summary"]["pss_peak_kib"], 100)
        self.assertEqual(result["summary"]["cpu_ticks"], 14)


@unittest.skipUnless(sys.platform == "linux" and hasattr(os, "pidfd_open") and os.getuid() != 0,
                     "unprivileged Linux with pidfd required")
class ChildTests(unittest.TestCase):
    def test_only_named_workers_and_whitelisted_files(self):
        with child() as proc:
            with patch.object(os, "open", wraps=os.open) as op, \
                    patch.object(os, "listdir", wraps=os.listdir) as listing:
                result = collect(proc, ("voice=w", "send=w"))
            self.assertEqual(result["slot_workers"], {"voice": "w", "send": "w"})
            self.assertEqual(result["summary"]["processes_peak"], 1)
            w = result["workers"]["w"]
            self.assertEqual(len(w["threads"]), 2)
            self.assertEqual(w["pss_peak_kib"], result["summary"]["pss_peak_kib"])
            self.assertGreater(w["pss_peak_kib"], 0)
            for row in w["threads"]:
                self.assertEqual(sum(p["samples"] for p in row["schedules"]), 2)
                for schedule in row["schedules"]:
                    self.assertIn("policy", schedule)
                    self.assertIn("rt_priority", schedule)
                    self.assertIn("nice", schedule)
            for call in op.call_args_list:
                name, flags = call.args
                self.assertEqual(flags & os.O_ACCMODE, os.O_RDONLY)
                self.assertFalse(flags & (os.O_CREAT | os.O_TRUNC | os.O_APPEND))
                if call.kwargs.get("dir_fd") is None:
                    self.assertEqual(name, f"/proc/{proc.pid}")
                else:
                    self.assertTrue(name.isdecimal() or name in {"task", "status", "stat", "smaps_rollup"})
            self.assertEqual(listing.call_count, 2)
            self.assertTrue(all(isinstance(c.args[0], int) for c in listing.call_args_list))
            output = json.dumps(result)
            for forbidden in ("private-fixture-marker", "/", "python", "cmdline", "environ", "Uid"):
                self.assertNotIn(forbidden, output)

    def test_cpu_and_context_switches_are_deltas(self):
        with child() as a, child() as b:
            with patch.object(trace.time, "sleep", side_effect=lambda _: command(a, "busy")):
                report = trace.collect([f"a={a.pid}", f"b={b.pid}"], ["one=a", "two=b"], 3, 1000)
            self.assertIsNotNone(report["summary"])
            self.assertEqual(report["summary"]["resource_samples"], 3)
            self.assertEqual(report["summary"]["processes_peak"], 2)
            self.assertGreater(report["workers"]["a"]["cpu_ticks"], 0)
            self.assertGreater(report["workers"]["a"]["voluntary"], 0)
            for key in ("cpu_ticks", "voluntary", "involuntary"):
                self.assertEqual(report["summary"][key], sum(w[key] for w in report["workers"].values()))

    def test_cli_and_expected_birth_token(self):
        with child() as proc:
            with trace.directory(f"/proc/{proc.pid}") as fd:
                birth = trace.stat(fd, proc.pid)[0]
            args = ["rt_trace", "--worker", f"w={proc.pid}@{birth}", "--slot", "slot-1=w",
                    "--samples", "2", "--interval-ms", "50"]
            output = io.StringIO()
            with patch.object(sys, "argv", args), redirect_stdout(output):
                self.assertEqual(trace.main(), 0)
            self.assertEqual(json.loads(output.getvalue())["slot_workers"], {"slot-1": "w"})
            args[2] = f"w={proc.pid}@{birth + 1}"
            output = io.StringIO()
            with patch.object(sys, "argv", args), redirect_stdout(output), patch.object(trace, "pss") as read_pss:
                self.assertEqual(trace.main(), 1)
            read_pss.assert_not_called()
            self.assertEqual(json.loads(output.getvalue())["workers"]["w"]["errors"], ["pid_reused"])

    def test_exit_during_collection_never_reopens_pid(self):
        with child() as proc:
            def exit_child(_):
                proc.stdin.close()
                proc.wait()

            with patch.object(trace.time, "sleep", side_effect=exit_child), \
                    patch.object(os, "pidfd_open", wraps=os.pidfd_open) as attach:
                result = collect(proc, samples=4)
            attach.assert_called_once_with(proc.pid)
            self.assertIsNone(result["summary"])
            w = result["workers"]["w"]
            self.assertEqual(w["errors"], ["exited"])
            self.assertEqual(w["samples"], 1)
            self.assertIsNone(w["cpu_ticks"])

    def test_loss_of_one_host_preserves_the_other_report_only(self):
        with child() as a, child() as b:
            def exit_first(_):
                if a.returncode is None:
                    a.stdin.close()
                    a.wait()

            with patch.object(trace.time, "sleep", side_effect=exit_first):
                report = trace.collect([f"a={a.pid}", f"b={b.pid}"], ["one=a", "two=b"], 3, 1000)
            self.assertIsNone(report["summary"])
            self.assertEqual(report["workers"]["a"]["errors"], ["exited"])
            self.assertEqual(report["workers"]["b"]["samples"], 3)
            self.assertEqual(report["workers"]["b"]["errors"], [])

    def test_identity_change_inside_snapshot_discards_sample(self):
        with child() as proc:
            real = trace.stat
            first_fd = None
            checks = 0

            def changed(fd, pid):
                nonlocal first_fd, checks
                start, ticks, schedule = real(fd, pid)
                if first_fd is None:
                    first_fd = fd
                if fd == first_fd:
                    checks += 1
                return start + int(checks >= 2), ticks, schedule

            with patch.object(trace, "stat", side_effect=changed):
                report = collect(proc)
            self.assertEqual(report["workers"]["w"]["errors"], ["pid_reused"])
            self.assertEqual(report["workers"]["w"]["samples"], 0)
            self.assertIsNone(report["summary"])

    def test_thread_exit_and_missing_pss_do_not_lower_totals(self):
        with child() as proc:
            with patch.object(trace.time, "sleep", side_effect=lambda _: command(proc, "retire")):
                report = collect(proc)
            self.assertIn("thread_churn", report["workers"]["w"]["errors"])
            self.assertIsNone(report["summary"])
            with patch.object(trace, "pss", side_effect=PermissionError("private-fixture-marker")):
                report = collect(proc)
            self.assertIsNone(report["summary"])
            self.assertIsNone(report["workers"]["w"]["pss_peak_kib"])
            self.assertEqual(report["workers"]["w"]["errors"], ["pss_unavailable"])
            self.assertNotIn("private-fixture-marker", json.dumps(report))

    def test_schedule_changes_and_counter_resets(self):
        with child() as proc:
            first = (100, 8, {(proc.pid, 1): ((0, 0, 0), (15, 20))})
            for ticks, switches, error in [(107, (18, 30), None), (99, (18, 30), "cpu_reset"),
                                           (107, (14, 30), "switch_reset")]:
                with self.subTest(error=error):
                    end = (ticks, 9, {(proc.pid, 1): ((2, 35, -1), switches)})
                    with patch.object(trace.Worker, "snapshot", side_effect=[first, end]), \
                            patch.object(trace.time, "sleep"):
                        result = collect(proc)
                    w = result["workers"]["w"]
                    if error:
                        self.assertEqual(w["errors"], [error])
                        self.assertIsNone(result["summary"])
                    else:
                        self.assertEqual((w["cpu_ticks"], w["voluntary"], w["involuntary"]), (7, 3, 10))
                        history = w["threads"][0]["schedules"]
                        self.assertEqual([(h["policy"], h["rt_priority"], h["samples"]) for h in history],
                                         [("OTHER", 0, 1), ("RR", 35, 1)])

    def test_slow_poll_does_not_create_catch_up_burst(self):
        with child() as proc:
            with patch.object(trace.time, "monotonic_ns", side_effect=[0, 80_000_000, 81_000_000]):
                report = collect(proc, samples=3)
            self.assertEqual(report["workers"]["w"]["errors"], ["sample_overrun"])
            self.assertEqual(report["workers"]["w"]["samples"], 1)
            self.assertIsNone(report["summary"])

    def test_owner_change_causes_no_memory_probe(self):
        with child() as proc:
            with patch.object(os, "fstat") as info, patch.object(trace, "pss") as read_pss:
                info.return_value.st_uid = os.getuid() + 1
                report = collect(proc)
            self.assertEqual(report["workers"]["w"]["errors"], ["not_owned"])
            read_pss.assert_not_called()


if __name__ == "__main__":
    unittest.main()
