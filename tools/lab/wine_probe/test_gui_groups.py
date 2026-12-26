#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Validate measured Win64 reports and intentional inconsistencies without executing any plugin."""
import argparse
import copy
from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import gui_groups as bench


class Evidence(unittest.TestCase):
    def setUp(self):
        tag = "03-open-shared"
        self.data = bench.series.decode(bench.series.read(folder / (tag + ".json")))
        self.log = (folder / (tag + ".log")).read_text(errors="replace")
        self.cycles = self.data["cycles"]

    def verify(self, log=None, data=None, mode="shared", gui=True):
        return bench.check_run(data or self.data, log or self.log, gui, mode, self.cycles)

    def test_valid(self):
        rows = bench.verify(folder)
        self.assertIn(len(rows), (4, 8))
        self.assertEqual(len({r['pcm_sha256'] for r in rows}), 1)
        self.assertEqual(len({r['state_sha256'] for r in rows}), 1)
        self.assertEqual([r["editors"] for r in rows], [0, 0, 4, 4, 4, 4, 0, 0][:len(rows)])

    def test_wedged_or_hidden(self):
        for log in (self.log.replace("ticks=", "ticks=0 ignored="),
                    self.log.replace("visible=4", "visible=3"),
                    self.log.replace("chunks=4", "chunks=3"),
                    self.log + "\nLAB_CLICK_GROUP visible=4 ticks=900 chunks=4\n"):
            with self.assertRaises(ValueError):
                self.verify(log)

    def test_integrity(self):
        for key in ("pcm_sha256", "state_sha256", "restored_sha256", "dropped", "gui", "deadline_misses"):
            bad = copy.deepcopy(self.data)
            bad[key] = False if key == "gui" else "invalid"
            with self.subTest(key=key), self.assertRaises(ValueError):
                self.verify(data=bad)
        with self.assertRaises(ValueError):
            self.verify(mode="isolated")
        with self.assertRaises(ValueError):
            self.verify(gui=False)

    def test_closed(self):
        self.assertNotIn("LAB_GUI_FOUR", bench.arguments(Path("/tmp/fixture"), False, "shared", 512))
        args = bench.arguments(Path("/tmp/fixture"), True, "shared", 512)
        self.assertIn("--unshare-all", args)
        self.assertNotIn("--bind", args)
        self.assertIn("LAB_GUI_FOUR", args)
        self.assertIn("/tmp/fixture/fixture/ClickProbe.dll", args)


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("folder", type=Path)
    folder = cli.parse_args().folder
    unittest.main(argv=[sys.argv[0]])
