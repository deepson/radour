#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Review saved evidence without loading a DSO, opening Wine, or running the benchmark."""
from contextlib import redirect_stdout
import io
import json
from pathlib import Path
import shutil
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import compare_writev as abba


class Comparison(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.directory = Path(temp.name) / "data"
        shutil.copytree(CAPTURE, self.directory)
        self.report = self.directory / "report.json"
        self.data = json.loads(self.report.read_bytes())
        self.first = self.directory / self.data["runs"][0]["file"]

    def verify(self):
        with redirect_stdout(io.StringIO()):
            return abba.verify(self.directory)

    def rejected(self):
        with self.assertRaises((ValueError, KeyError, TypeError, OSError)):
            self.verify()

    def change(self):
        self.report.write_bytes(abba.current.encode(self.data))
        self.rejected()

    def test_exact(self):
        rows = self.verify()
        self.assertEqual(len(rows), 8)
        self.assertEqual(self.data["cycles"] * len(rows), 65536)

    def test_reverse_labels(self):
        self.data["runs"][1]["variant"] = "control"
        self.change()

    def test_unknown_module(self):
        self.data["native"]["control"] = self.data["native"]["writev"]
        self.change()

    def test_truncation(self):
        self.data["runs"].pop()
        self.change()

    def test_timestamp(self):
        self.data["runs"][3]["wake_ns"]["max"] += 1
        self.change()

    def test_drop_events(self):
        raw = json.loads(self.first.read_bytes())
        raw["dropped"] = 1
        self.first.write_bytes(abba.current.encode(raw))
        self.rejected()

    def test_invalid_audio(self):
        raw = json.loads(self.first.read_bytes())
        raw["pcm_sha256"] = "0"*64
        self.first.write_bytes(abba.current.encode(raw))
        self.rejected()

    def test_missing_priority(self):
        file = self.first.with_suffix(".log")
        text = file.read_bytes()
        self.assertIn(b"LAB_SCHEDULER", text)
        file.write_bytes(text.replace(b"LAB_SCHEDULER", b"SKIPPED"))
        self.rejected()


if __name__ == "__main__":
    CAPTURE = Path(sys.argv.pop(1)).resolve(strict=True)
    unittest.main()
