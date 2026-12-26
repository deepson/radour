#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Offline verification tests using only the reports created by proton_latency.py."""
from contextlib import redirect_stdout
import io
import json
from pathlib import Path
import shutil
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import proton_latency as pl

CAPTURE = None


class Evidence(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.directory = Path(temp.name) / "copy"
        shutil.copytree(CAPTURE, self.directory)
        self.file = self.directory / "report.json"
        report = json.loads(self.file.read_bytes())
        self.first = self.directory / ("00-128-isolated-experimental" if report["smoke"] else "00-64-isolated-studio")
        self.raw, self.log = self.first.with_suffix(".json"), self.first.with_suffix(".log")

    def fail_replay(self):
        with self.assertRaises((ValueError, KeyError, TypeError, OSError)):
            pl.verify(self.directory)

    def test_read(self):
        with redirect_stdout(io.StringIO()):
            pl.verify(self.directory)

    def test_version(self):
        data = self.log.read_bytes()
        self.assertIn(b"wine version:", data)
        self.log.write_bytes(data.replace(b"wine version:", b"wrong version:", 1))
        self.fail_replay()

    def test_order(self):
        self.raw.rename(self.directory / "unexpected.json")
        self.fail_replay()

    def test_record(self):
        data = json.loads(self.raw.read_bytes())
        original = self.raw.read_bytes()
        for key in ("pcm_sha256", "restored_sha256", "deadline_misses", "block_size", "cycles", "gui"):
            with self.subTest(key=key):
                self.raw.write_bytes(pl.current.encode({**data, key: None}))
                self.fail_replay()
        self.raw.write_bytes(original)

    def test_inventory(self):
        data = json.loads(self.file.read_bytes())
        for key in ("experimental_files_sha256", "auto_grouping_allowed", "proton_launcher", "hardware_xruns"):
            with self.subTest(key=key):
                self.file.write_bytes(pl.current.encode({**data, key: "unexpected"}))
                self.fail_replay()

    def test_sandbox(self):
        directory = self.directory / "no-stage"
        for label in pl.WINE:
            args = pl.command(directory, label, "shared", 64, 4096)
            for flag in ("--unshare-all", "--clearenv", "--die-with-parent", "--new-session"):
                self.assertIn(flag, args)
            self.assertNotIn("--bind", args)
            self.assertNotIn("--share-net", args)
            self.assertNotIn("/dev/snd", args)
            self.assertEqual("WINEDLLPATH" in args, label == "experimental")
            self.assertEqual(str(directory / "experimental") in args, label == "experimental")
            self.assertNotIn("proton", args)
        with self.assertRaises(ValueError):
            pl.command(directory, "custom", "shared", 128, 4096)


if __name__ == "__main__":
    CAPTURE = Path(sys.argv.pop(1)).resolve(strict=True)
    unittest.main()
