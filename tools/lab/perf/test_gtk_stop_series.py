#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Синтетические проверки серий и отчёта. Вызов редактора заменён записью CSV.

python3 -B tools/lab/perf/test_gtk_stop_series.py -v
"""
from contextlib import redirect_stderr, redirect_stdout
import csv
import fcntl
import io
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

if __package__:
    from . import gtk_stop_series as series
else:
    import gtk_stop_series as series


class Series(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name) / "archive"
        self.studio = Path(tmp.name) / "studio"
        lib = self.studio / "lib/ardour9"
        (lib / "backends").mkdir(parents=True)
        for path in (self.studio / "start.sh", lib / "ardour-9.8", lib / "libcanvas.so",
                     lib / "libardour.so", lib / "backends/libdummy_audiobackend.so"):
            path.write_bytes(b"fixture")
        (lib / "ardour-9.8").chmod(0o700)
        self.calls = []
        self.failure = None
        mock = patch.object(series.subprocess, "run", self.generate)
        mock.start()
        self.addCleanup(mock.stop)

    def generate(self, cmd, **kwargs):
        self.assertEqual(cmd[2:4], [series.HERE / "gtk_stop.py", self.studio])
        self.assertTrue(kwargs["check"])
        n = int(cmd[cmd.index("--regions") + 1])
        takes = int(cmd[cmd.index("--repeats") + 1]) + 1
        self.calls.append(n)
        times = cmd[cmd.index("--csv") + 1]
        with times.open("x", newline="") as fp:
            writer = csv.writer(fp)
            writer.writerow(series.report.COLUMNS)
            for i in range(takes):
                pending = 99_000_000 if not i else i * 1000
                writer.writerow((n, i, n + i + 1, 200, pending, 20, 130, pending + 151))
                if self.failure == "interrupt":
                    raise KeyboardInterrupt
        with times.with_suffix(".exit.csv").open("x", newline="") as fp:
            writer = csv.writer(fp)
            writer.writerow(series.report.EXIT_COLUMNS)
            if self.failure == "timeout":
                writer.writerow((n, takes, 600, "", 90000000, "timeout", ""))
            else:
                config = 600 if self.calls.count(n) % 2 else ""
                writer.writerow((n, takes, config, 750000, 750000, "ok", 0))
        if self.failure == "process":
            raise subprocess.CalledProcessError(1, cmd)
        if self.failure == "update":
            (self.studio / "start.sh").write_text("changed")

    def command(self, *args):
        argv = ["series", str(self.root), *map(str, args)]
        with patch.object(sys, "argv", argv), redirect_stderr(io.StringIO()), redirect_stdout(io.StringIO()) as out:
            series.main()
        return out.getvalue()

    def test_thresholds(self):
        quantiles = series.quantiles
        self.assertEqual(quantiles([]), (None,) * 4)
        self.assertEqual(quantiles([1]), (None, None, None, 1))
        self.assertEqual(quantiles(range(1, 20)), (10, None, None, 19))
        self.assertEqual(quantiles(range(20, 0, -1)), (10.5, 19, None, 20))
        self.assertEqual(quantiles(range(1, 100)), (50, 95, None, 99))
        self.assertEqual(quantiles(range(1, 101)), (50.5, 95, 99, 100))
        self.assertEqual(quantiles(range(1, 102)), (51, 96, 100, 101))

    def test_report_and_resume(self):
        options = ("--studio", self.studio)
        partial = self.command(*options, "--limit", 5)
        self.assertEqual(self.calls, [10, 100, 1000, 10000, 10])
        self.assertIn("Промежуточный отчёт", partial)
        self.assertIn("| 10 | 2 | Space → .pending | 20 | 5.5000 | 10.0000 | — |", partial)
        self.assertIn("| 10 | 2 | Ctrl+Q → config | 1 | — | — | — | 0.6000 |", partial)
        self.assertEqual(self.command("--report"), partial)
        complete = self.command(*options)
        self.assertEqual(self.calls, list(series.REGIONS) * 10)
        self.assertIn("40/40", complete)
        self.assertIn("| 10000 | 10 | Space → кнопка | 100 | 5.6510 | 10.1510 | 10.1510 | 10.1510 |", complete)
        self.assertIn("| 1000 | 10 | Ctrl+Q → выход | 10 | 750.0000 | — | — |", complete)
        self.assertNotIn("99000.", complete)
        self.assertEqual(self.command(*options), complete)
        self.assertEqual(len(self.calls), 40)
        self.studio.rename(self.studio.with_name("moved"))
        self.assertEqual(self.command("--report"), complete)

    def test_incomplete_launch(self):
        settings = series.plan([10], 1, 3, series.fingerprint(self.studio))
        for failure, error in (("interrupt", KeyboardInterrupt), ("process", subprocess.CalledProcessError),
                               ("timeout", ValueError), ("update", ValueError)):
            self.failure = failure
            with self.assertRaises(error), redirect_stderr(io.StringIO()):
                series.collect(self.root, self.studio, settings)
            self.assertFalse(list(self.root.glob("run-*")))
        self.failure = None
        (self.studio / "start.sh").write_bytes(b"fixture")
        result = self.command("--studio", self.studio, "--regions", 10, "--launches", 1, "--repeats", 3)
        self.assertIn("Не учтены незавершённые попытки (4)", result)
        self.assertIn("| 10 | 1 | Space → .pending | 3 | 2.0000 | — | — | 3.0000 |", result)
        self.assertEqual(len(list(self.root.glob(".partial-*/times.csv"))), 4)

    def test_exclusive_launch(self):
        self.root.mkdir()
        (self.root / ".plan-aborted").write_text("{")
        settings = series.plan([100], 1, 1, series.fingerprint(self.studio))
        fd = os.open(self.root, os.O_DIRECTORY)
        try:
            fcntl.flock(fd, fcntl.LOCK_EX)
            with self.assertRaises(BlockingIOError):
                series.collect(self.root, self.studio, settings)
        finally:
            os.close(fd)
        self.assertEqual(self.calls, [])
        self.command("--studio", self.studio, "--regions", 100, "--launches", 1, "--repeats", 1)
        self.assertEqual(self.calls, [100])

    def test_reject_inconsistent_archive(self):
        options = ("--studio", self.studio, "--repeats", 2)
        self.command(*options, "--limit", 1)
        for change in (("--repeats", 3), ("--launches", 3), ("--regions", 100)):
            with self.assertRaises(SystemExit):
                self.command(*options, *change)
        side = self.root / "run-0001-10/times.exit.csv"
        data = side.read_text()
        side.write_text(data.replace("10,3,", "10,4,"))
        with self.assertRaises(SystemExit):
            self.command(*options)
        side.write_text(data)
        times = side.with_name("times.csv")
        original = times.read_text()
        for bad in (original.replace("10,1,12,", "10,1,99,"), original.replace("1151", "1154")):
            times.write_text(bad)
            with self.assertRaises(SystemExit):
                self.command(*options)
        times.write_text(original)
        (self.studio / "lib/ardour9/libardour.so").write_bytes(b"new")
        with self.assertRaises(SystemExit):
            self.command(*options)
        side.unlink()
        with self.assertRaises(SystemExit):
            self.command("--report")
        self.assertEqual(self.calls, [10])


if __name__ == "__main__":
    unittest.main()
