#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Validate the GUI proxy fixture and its detectors. Never starts GTK or X11."""
import base64
import contextlib
import csv
import hashlib
import io
import os
from pathlib import Path
import shlex
import subprocess
import tempfile
import time
import unittest
import xml.etree.ElementTree as ET

import test_gui_proxy as ui

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
# Explicit boundary cases independent of the GUI's inverse schedule.
TARGETS = {
    0: (0, 0), 10: (0, 0), 19: (9, 0), 20: (10, 0), 22: (10, 0), 23: (10, 6),
    25: (10, 6), 26: (10, 0), 29: (10, 0), 30: (11, 0), 49: (30, 0),
    50: (31, 3), 51: (31, 3), 52: (32, 3), 56: (34, 3), 57: (34, 0),
    87: (49, 5), 90: (51, 5), 91: (51, 0), 92: (52, 0), 132: (72, 2), 137: (74, 0),
}


class Checks(unittest.TestCase):
    def test_isolation(self):
        with self.assertRaises(RuntimeError):
            ui.prepare()
        with self.assertRaises(RuntimeError):
            ui.exercise(None, None, None, None, None)

    def test_config(self):
        with tempfile.TemporaryDirectory() as work:
            folder = Path(work)
            file = folder / "Studio.ardour"
            file.write_text("""<Session><Config><Option name="auto-play" value="1"/></Config>
                <TempoMap superclocks-per-second="282240000"/><Extra>
                <DAWLabSubtitles><Chunk>old</Chunk><Track id="1" lead-ms="2000"/>
                </DAWLabSubtitles></Extra></Session>""")
            view = folder / "instant.xml"
            view.write_text('<instant><DAWLabMonitor source="0"/><Editor zoom="105"/></instant>')
            ui.configure(file, ui.MOVIE)
            tree = ET.parse(file)
            self.assertEqual(tree.find("Config/Option").get("value"), "0")
            doc = tree.find("Extra/DAWLabSubtitles")
            self.assertEqual(base64.b64decode(doc.find("Chunk").text, validate=True), ui.ASS.encode())
            self.assertEqual(doc.find("Track").get("lead-ms"), "0")
            monitor = ET.parse(view).find("DAWLabMonitor")
            self.assertEqual(monitor.get("video"), str(ui.MOVIE))
            self.assertEqual(monitor.get("start-ms"), "1000")
            self.assertNotIn("proxy", monitor.attrib)
            state = ET.parse(view)
            self.assertEqual(state.find("Editor").get("nudge-clock-value"), "a28224000@a0")
            state.find("Editor").set("playhead", "633600")
            state.write(view)
            self.assertEqual(ui.saved_state(file), 633600)
            state.find("DAWLabMonitor").set("proxy", "1")
            state.write(view)
            with self.assertRaises(AssertionError):
                ui.saved_state(file)

    def test_wait(self):
        def run(seq, stable=.16):
            now = [0.]
            values = iter(seq)

            def sleep(interval):
                now[0] += interval

            return ui.wait_for("probe", lambda: next(values, seq[-1]), bool, stable=stable,
                               timeout=.5, interval=.05, clock=lambda: now[0], sleep=sleep)

        self.assertTrue(run([False, True]))
        with self.assertRaises(TimeoutError):
            run([False])
        with self.assertRaises(AssertionError):
            run([False, True, False])
        with self.assertRaises(TimeoutError):
            run([True], stable=1)

    def test_bad_pixels(self):
        with self.assertRaises(ValueError):
            ui.decode(b"")
        for pixel in (0, 128, 255):
            self.assertEqual(ui.decode(bytes([pixel]) * ui.WIDTH * ui.HEIGHT * 4)[2], "blank")

    def test_empty_screen(self):
        border = bytes((61, 61, 61, 255)) * 2
        row = border + bytes((0, 0, 0, 255)) * (ui.WIDTH - 4) + border
        pixels = bytearray(row * ui.HEIGHT)
        self.assertTrue(ui.empty_screen(pixels))
        for x, y in ((2, 0), (ui.WIDTH - 3, 15)):
            for channel in range(3):
                position = (y * ui.WIDTH + x) * 4 + channel
                pixels[position] = 1
                self.assertFalse(ui.empty_screen(pixels))
                pixels[position] = 0
        # A valid frame zero has bright sentinel cells at each end.
        for cell in (0, 15):
            pixels[((2 * cell + 1) * ui.WIDTH // 32) * 4 + 1] = 255
        with self.assertRaisesRegex(AssertionError, "Frame 0"):
            ui.empty_screen(pixels)

    def test_queue(self):
        with tempfile.TemporaryDirectory() as tmp:
            cache = Path(tmp)
            final = cache / "movie.proxy"
            part = cache / ".part-fixture"
            self.assertEqual(ui.queue_state(cache, final), ("idle", 0))
            part.write_bytes(b"building")
            self.assertEqual(ui.queue_state(cache, final), ("writing", 8))
            part.unlink()
            self.assertEqual(ui.queue_state(cache, final), ("idle", 0))
            part.write_bytes(b"done")
            part.rename(final)
            self.assertEqual(ui.queue_state(cache, final), ("ready", 4))
            os.link(final, part)
            self.assertEqual(ui.queue_state(cache, final), ("publishing", 4))
            part.unlink()
            part.touch()
            with self.assertRaises(AssertionError):
                ui.queue_state(cache, final)

    def test_cancel_observer(self):
        class Replay(ui.Screen):
            def __init__(self, rows):
                self.rows = iter(rows)
                self.events = []
                self.report = io.StringIO()
                self.csv = csv.writer(self.report)

            def snapshot(self):
                return next(self.rows)

            def toggle(self):
                self.events.append("toggle")

            def editor(self):
                self.events.append("editor")

        def sample(state, size, mode="original"):
            return 10, 6, mode, 216, 517, state, size

        idle = sample("idle", 0)
        first = sample("writing", 4096)
        growing = sample("writing", 8192)
        published = sample("ready", 40960)
        with contextlib.redirect_stdout(io.StringIO()):
            with self.assertRaises(AssertionError):
                Replay([first, first, published]).cancel(23)
            with self.assertRaises(AssertionError):
                Replay([first, growing, published]).cancel(23)
            with self.assertRaises(AssertionError):
                Replay([first, sample("writing", 8192, "proxy"), published]).cancel(23)
            replay = Replay([idle, first, growing] + [idle] * 100)
            replay.cancel(23)
            self.assertEqual(replay.events, ["toggle", "toggle", "editor"])
            self.assertIn("cancelled,2300,10,6,original,216,517,idle", replay.report.getvalue())

    def test_cursor(self):
        screen = object.__new__(ui.Screen)
        row = bytearray(1520 * 4)
        screen.capture = lambda *args: row
        self.assertIsNone(screen.cursor())
        for px in (333, 517, 1389):
            row[:] = bytes(len(row))
            begin = (px - 320) * 4
            row[begin:begin + 4] = bytes([0, 0, 241, 255])
            self.assertEqual(screen.cursor(), px)

    def test_pixels(self):
        with tempfile.TemporaryDirectory(prefix="lab-proxy-oracle-") as work:
            folder = Path(work)
            cache = folder / "cache/dawlab-video-v1"
            env = dict(os.environ, HOME=work, XDG_CACHE_HOME=str(folder / "cache"),
                       XDG_CONFIG_HOME=work, XDG_DATA_HOME=work, TMPDIR=work)
            for name in ("DISPLAY", "WAYLAND_DISPLAY", "CARGO_TARGET_DIR"):
                env.pop(name, None)
            flags = subprocess.check_output(["pkg-config", "--cflags", "--libs", "libavformat", "libavcodec",
                                             "libavutil", "libswscale", "libass", "glibmm-2.4", "cairo"], env=env, text=True)
            binary = folder / "render"
            subprocess.run([*shlex.split(os.environ.get("CXX", "c++")), "-std=c++17", "-O1", "-Wall", "-Wextra",
                            "-I", ROOT / "gtk2_ardour", HERE / "test_gui_proxy_render.cc", *shlex.split(flags),
                            "-pthread", "-o", binary], cwd=folder, env=env, check=True, timeout=90)
            path = folder / "monitor.mkv"
            (folder / "monitor.ass").write_text(ui.ASS, encoding="utf-8")
            ui.movie(path, env=env)
            final = cache / (hashlib.sha256(path.read_bytes()).hexdigest() + ".proxy")
            spans = {"original": [], "proxy": []}
            with tempfile.TemporaryFile(dir=work) as images:
                with subprocess.Popen([binary, folder, *map(str, TARGETS)], cwd=folder, env=env, stdout=images) as proc:
                    sizes = set()
                    try:
                        deadline = time.monotonic() + 30
                        while proc.poll() is None:
                            if time.monotonic() >= deadline:
                                self.fail("Headless renderer stalled")
                            state, size = ui.queue_state(cache, final)
                            if state == "writing" and size > 0:
                                sizes.add(size)
                            time.sleep(.005)
                    finally:
                        if proc.poll() is None:
                            proc.kill()
                    self.assertEqual(proc.returncode, 0)
                    self.assertGreaterEqual(len(sizes), 2)
                self.assertEqual(ui.queue_state(cache, final)[0], "ready")
                ui.verify_index(final, path, ui.FRAMES * ui.LOOPS)
                images.seek(0)
                for step, mode in enumerate(("original", "proxy", "proxy", "original")):
                    for tick, goal in TARGETS.items():
                        self.assertEqual(ui.expected(tick), goal)
                        if step == 2:
                            goal = goal[0], 7 if 132 <= tick < 137 else 0
                        data = images.read(ui.WIDTH * ui.HEIGHT * 4)
                        sample = ui.decode(data)
                        self.assertEqual(sample[:3], (*goal, mode), f"tick {tick}: {sample}")
                        spans[mode].append(sample[3])
                self.assertEqual(images.read(1), b"")
            with final.open("r+b") as output:
                output.seek(-1, os.SEEK_END)
                byte = output.read(1)
                output.seek(-1, os.SEEK_END)
                output.write(bytes([byte[0] ^ 1]))
            with self.assertRaises(AssertionError):
                ui.verify_index(final, path, ui.FRAMES * ui.LOOPS)
            print("Red spans", {name: (min(row), max(row)) for name, row in spans.items()})


if __name__ == "__main__":
    unittest.main(verbosity=2)
