# SPDX-License-Identifier: GPL-3.0-or-later
"""Synthetic timing and CSV checks for gtk_stop.py. No server, GUI or engine."""
from contextlib import redirect_stdout
import csv
import io
from pathlib import Path
import runpy
import sys
import tempfile
import threading
from types import SimpleNamespace
import unittest
from unittest.mock import patch

if __package__:
    from . import gtk_stop as probe
else:
    import gtk_stop as probe


class EarlyKey(unittest.TestCase):
    def test_archived_observations(self):
        here = Path(__file__).parent
        sizes = [10, 100, 1000, 10000]
        with (here / "gtk_stop_early.csv").open(newline="") as fp:
            data = csv.DictReader(fp)
            self.assertEqual(tuple(data.fieldnames), tuple(probe.EARLY_COLUMNS))
            seen = []
            for record in data:
                row = {k: int(v) for k, v in record.items()}
                self.assertGreaterEqual(min(row.values()), 0)
                seen.append((row["initial"], row["trial"]))
                self.assertEqual(row["regions_after"], sum(seen[-1]) + 1)
                self.assertGreater(min(row["baseline_us"], row["stop_pending_us"], row["key_visible_us"]), 0)
                # The .pending observation runs independently of the visible response.
                rounding = row["stop_visible_us"] - row["stop_key_us"] - row["key_visible_us"]
                self.assertIn(rounding, (0, 1))
            self.assertEqual(seen, [(size, trial) for size in sizes for trial in range(4)])
        with (here / "gtk_stop_early.exit.csv").open(newline="") as fp:
            exits = list(csv.DictReader(fp))
            self.assertEqual([int(row["initial"]) for row in exits], sizes)
            for row in exits:
                self.assertEqual((row["takes"], row["status"], row["returncode"]), ("4", "ok", "0"))
                self.assertEqual(row["observed_us"], row["quit_exit_us"])
                self.assertLessEqual(int(row["quit_config_us"]), int(row["observed_us"]))

    def test_both_orders(self):
        for file_first in (True, False):
            sent, visible, published = (threading.Event() for _ in range(3))
            caller = threading.get_ident()
            keys = []

            def send(key):
                self.assertEqual(threading.get_ident(), caller)
                keys.append(key)
                if key == "grave":
                    sent.set()
                    return 130
                return 100

            def publication(fd, name):
                self.assertNotEqual(threading.get_ident(), caller)
                self.assertEqual((fd, name), (5, b"Studio.pending"))
                self.assertTrue(sent.wait(2))
                if not file_first:
                    self.assertTrue(visible.wait(2))
                published.set()
                return 200

            def button():
                self.assertEqual(threading.get_ident(), caller)
                if file_first:
                    self.assertTrue(published.wait(2))
                return "on"

            def stamp():
                visible.set()
                return 320 if file_first else 170

            with self.subTest(file_first=file_first), patch.object(probe, "wait_rename", publication), \
                    patch.object(probe, "clock", stamp):
                row = probe.observe_early(5, send, "space", "grave", button, "on")
                self.assertEqual(keys, ["space", "grave"])
                self.assertTrue(published.is_set() and visible.is_set())
                self.assertEqual(row, (30, 100, 190, 220) if file_first else (30, 100, 40, 70))

    def test_csv_modes(self):
        with tempfile.TemporaryDirectory() as tmp:
            for early in (False, True):
                filename = "early.csv" if early else "times.csv"
                path = Path(tmp) / filename
                phase = "stop_key_us,stop_pending_us" if early else "stop_pending_us,pending_key_us"
                header = f"initial,trial,regions_after,baseline_us,{phase},key_visible_us,stop_visible_us"
                total = 6 if early else 9
                sample = header + f"\n10,0,11,1,2,3,4,{total}\n10,1,12,1,2,3,4,{total}\n"

                def fake(studio, folder, scenario, timeout):
                    self.assertEqual((folder/"options").read_text().endswith(" early"), early)
                    (folder/filename).write_text(sample)

                args = ["gtk_stop.py", tmp, "--regions", "10", "--repeats", "1", "--csv", str(path)]
                if early:
                    args.append("--early-key")
                with self.subTest(early=early), patch.object(sys, "argv", args), \
                        patch.dict(sys.modules, {"test_gui": SimpleNamespace(run_isolated=fake)}), \
                        redirect_stdout(io.StringIO()):
                    runpy.run_path(probe.__file__, run_name="__main__")
                    self.assertEqual(path.read_text(), sample)


if __name__ == "__main__":
    unittest.main()
