#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Check the real video monitor against the editor transport on a private X server.

Run python3 -B tools/lab/test_gui_monitor.py --keep /path/to/new-directory [studio]
Needs test_gui.py prerequisites, FFmpeg with libx264 and DejaVu Sans. Results are
key-to-visible times on Xvfb including the Dummy transport, GTK and polling.
They do not measure display scan-out or physical audio/video synchronisation.
"""
import argparse
import base64
import csv
import ctypes as c
import os
from pathlib import Path
import statistics
import subprocess
import tempfile
import time
import xml.etree.ElementTree as ET

SESSION = Path("/test/Studio/Studio.ardour")
MOVIE = Path("/test/home/monitor.mkv")


def prepare():
    if __file__ != "/scenario.py" or Path.cwd() != Path("/test") or os.getenv("HOME") != "/test/home":
        raise RuntimeError("Run through test_gui.run_isolated")
    # A short H.264 movie with a luma stripe and a frame counter above a dark field.
    frames = bytearray()
    for i in range(160):
        bits = [1, 0] + [(i >> bit) & 1 for bit in range(12)] + [0, 1]
        stripe = b"".join(bytes([245 if bit else 8]) * 20 for bit in bits)
        frames += bytes([242]) * (320 * 10) + stripe * 30 + bytes([40]) * (320 * 140)
    subprocess.run(["ffmpeg", "-v", "error", "-nostdin", "-filter_threads", "1",
                    "-f", "rawvideo", "-pix_fmt", "gray", "-s", "320x180", "-r", "10",
                    "-i", "pipe:0", "-c:v", "libx264", "-threads", "1", "-pix_fmt", "yuv420p",
                    "-g", "100", "-bf", "3", "-x264-params", "scenecut=0:b-adapt=0:open-gop=0",
                    "-crf", "16", MOVIE], input=frames, check=True, timeout=30)
    tree = ET.parse(SESSION)
    tree.find("Config/Option[@name='auto-play']").set("value", "0")
    ticks = int(tree.find("TempoMap").attrib["superclocks-per-second"])
    cues = tree.find("Extra/DAWLabSubtitles")
    cues.set("source", str(SESSION.with_suffix(".ass")))
    for target in [cues, *cues.findall("Track")]:
        target.set("lead-ms", "0")
    original = SESSION.with_suffix(".ass").read_text(encoding="utf-8")
    ass = original.split("Dialogue:", 1)[0].replace("Sans,26", "Sans,46") + (
        r"Dialogue: 0,0:00:02.30,0:00:02.60,Default,Ника,0,0,0,,{\1c&H00FFFF&}НИКА" "\n"
        r"Dialogue: 0,0:00:05.00,0:00:05.70,Default,Ян,0,0,0,,{\1c&HFFFF00&}ЯН" "\n"
        r"Dialogue: 0,0:00:08.70,0:00:09.10,Default,Ника,0,0,0,,{\1c&HFF00FF&}ПЛАН" "\n"
        r"Dialogue: 0,0:00:13.20,0:00:13.70,Default,Ника,0,0,0,,{\1c&H00FF00&}СНЯТО" "\n")
    SESSION.with_suffix(".ass").write_text(ass, encoding="utf-8")
    cues.find("Chunk").text = base64.b64encode(ass.encode()).decode()
    tree.write(SESSION, encoding="utf-8", xml_declaration=True)
    view = SESSION.parent / "instant.xml"
    tree = ET.parse(view)
    tree.find("DAWLabMonitor").set("video", "")
    # One 100 ms nudge is one frame. At 48 kHz and 600 samples/pixel this is 8 px.
    tree.find("Editor").attrib.update({"nudge-clock-value": f"a{ticks // 10}@a0",
                                       "zoom": "600", "follow-playhead": "0"})
    tree.write(view, encoding="utf-8", xml_declaration=True)


def exercise(proc, x, xt, d, key):
    root = x.XDefaultRootWindow(d)

    def click(px, py):
        xt.XTestFakeMotionEvent(d, -1, px, py, 0)
        for down in (1, 0):
            xt.XTestFakeButtonEvent(d, 1, down, 0)
            x.XFlush(d)
            time.sleep(.06)

    def tap(names):
        # test_gui.key deliberately sleeps after each key, which would bias timing.
        codes = [x.XKeysymToKeycode(d, x.XStringToKeysym(k.encode())) for k in names.split("+")]
        assert all(codes), names
        start = time.monotonic_ns()
        for state, order in ((1, codes), (0, reversed(codes))):
            for code in order:
                xt.XTestFakeKeyEvent(d, code, state, 0)
        x.XFlush(d)
        return start

    # With no WM, ArdourDialog centres on the pointer as in test_gui_role.py.
    # Xvfb supplies 24-bit TrueColor, little-endian BGRX in four bytes per pixel.
    mx, my = 1355 - 360, 678 - 267
    high = bytes(int(i >= 190) for i in range(256))

    def observe():
        # Read both the frame ID and its subtitle from the same X image.
        image = x.XGetImage(d, root, mx, my + 55, 720, 340, c.c_ulong(-1), 2)
        assert image, "Cannot read monitor"
        try:
            row = c.string_at(image.contents.data, 720 * 4)
            text = c.string_at(image.contents.data + (310 - 55) * 720 * 4, 720 * 80 * 4)
        finally:
            x.XDestroyImage(image)
        cells = [row[((2 * i + 1) * 720 // 32) * 4 + 1] for i in range(16)]
        ident = None
        if not any(60 < value < 190 for value in cells):
            bits = [value >= 190 for value in cells]
            if bits[:2] == [1, 0] and bits[-2:] == [0, 1]:
                ident = sum(bit << i for i, bit in enumerate(bits[2:14]))
        # The bottom strip is dark grey except for ASS. Require at least 100
        # bright pixels per channel. Mask bits are red=4, green=2, blue=1.
        colour = sum(1 << i for i in range(3) if text[i::4].translate(high).count(1) >= 100)
        return ident, colour

    def cursor():
        image = x.XGetImage(d, root, 320, 150, 1520, 1, c.c_ulong(-1), 2)
        assert image, "Cannot read timeline"
        try:
            offset = c.string_at(image.contents.data, 1520 * 4).find(bytes((0, 0, 241)))
            return 320 + offset // 4 if offset >= 0 else None
        finally:
            x.XDestroyImage(image)

    def expected_colour(index):
        for start, end, colour in ((23, 26, 6), (50, 57, 3), (87, 91, 5), (132, 137, 2)):
            if start <= index < end:
                return colour
        return 0

    records = []

    def expect(phase, start, target):
        goal = target, expected_colour(target)
        goal_pixel = 333 + target * 8
        deadline = start + 4_000_000_000
        picture_at = cursor_at = stable_at = None
        sequence = []
        while time.monotonic_ns() < deadline:
            if proc.poll() is not None:
                raise RuntimeError(f"DAWLab exited during {phase}")
            picture = observe()
            now = time.monotonic_ns()
            picture_at = (picture_at or now) if picture == goal else None
            position = cursor()
            cursor_at = (cursor_at or time.monotonic_ns()) if position == goal_pixel else None
            if not sequence or sequence[-1] != (picture, position):
                sequence.append((picture, position))
            if picture == goal and position == goal_pixel:
                if stable_at is None:
                    stable_at = now
                if now - stable_at >= 100_000_000:
                    break
            elif stable_at is not None:
                raise AssertionError(f"{phase} lost correct frame or cursor {sequence}")
            time.sleep(.004)
        else:
            raise TimeoutError(f"{phase} expected {goal} and cursor x={goal_pixel}, observed {sequence[-12:]}")
        video_ms = round((picture_at - start) / 1e6, 3)
        cursor_ms = round((cursor_at - start) / 1e6, 3)
        records.append((phase, *picture, position, cursor_ms, video_ms))
        print(f"{phase:17} ID {target:3} ASS {goal[1]} cursor {cursor_ms:7.3f} ms  image {video_ms:7.3f} ms", flush=True)

    def go(phase, keys, target):
        expect(phase, tap(keys), target)

    click(193, 371)  # Ника
    xt.XTestFakeMotionEvent(d, -1, 1355, 678, 0)
    x.XFlush(d)
    key("Control_L+Alt_L+End")
    time.sleep(.4)
    assert observe()[0] is None, "A frame appeared before selecting a movie"
    # Use the GTK chooser and the sandbox's own Home directory. No saved path.
    click(mx + 335, my + 420)
    time.sleep(.4)
    key("Alt_L+Home")
    time.sleep(.2)
    key("Control_L+l")
    key("Control_L+a")
    for sym in MOVIE.name:
        tap("period" if sym == "." else sym)
    time.sleep(.25)
    go("choose-video", "Return", 0)
    click(193, 371)
    xt.XTestFakeMotionEvent(d, -1, 860, 678, 0)
    x.XFlush(d)

    go("track-next", "Alt_L+Page_Down", 23)
    go("track-next", "Alt_L+Page_Down", 87)  # skip Ян
    go("track-prev", "Alt_L+Page_Up", 23)
    for frame in (22, 21, 20, 19):
        go("step-back", "Alt_L+Left", frame)
    for frame in range(20, 27):
        go("step-forward", "Alt_L+Right", frame)
    go("step-back", "Alt_L+Left", 25)
    go("project-next", "Control_L+Alt_L+Page_Down", 50)
    go("track-next", "Alt_L+Page_Down", 87)
    go("track-next", "Alt_L+Page_Down", 132)
    go("track-prev", "Alt_L+Page_Up", 87)
    go("project-prev", "Control_L+Alt_L+Page_Up", 50)
    go("track-prev", "Alt_L+Page_Up", 23)
    # Two rapid jumps. Measure from the second request and reject any later
    # reversion to the intermediate frame during the 100 ms observation period.
    tap("Alt_L+Page_Down")
    go("burst-last", "Alt_L+Page_Down", 132)
    click(mx + 670, my + 515)
    time.sleep(.3)
    key("Control_L+q")
    status = proc.wait(timeout=12)
    assert status == 0, status
    state = ET.parse(SESSION.parent / "instant.xml")
    assert int(state.find("Editor").attrib["playhead"]) == 132 * 4800
    monitor = state.find("DAWLabMonitor")
    assert monitor.get("video") == str(MOVIE) and monitor.get("source") == "1", monitor.attrib
    with open("monitor.csv", "x", newline="") as output:
        writer = csv.writer(output)
        writer.writerow(("action", "frame", "ass_rgb_mask", "cursor_px", "cursor_ms", "image_ms"))
        writer.writerows(records)
    # Check the whole log after shutdown, including asynchronous file completion.
    log = Path("gui.log").read_text(errors="replace")
    for attribute in ("is-hidden", "is-backup"):
        message = f"GFileInfo created without standard::{attribute}"
        if message in log:
            raise AssertionError(f"{message} ({log.count(message)} occurrences in gui.log)")
    values = [row[-1] for row in records[1:]]
    print(f"PASS  {len(values)} seeks, Xvfb image median {statistics.median(values):.3f} ms, max {max(values):.3f} ms")


if __name__ == "__main__":
    from test_gui import run_isolated
    root = Path(__file__).resolve().parents[2]
    default = root / "local/Studio" if (root / "local/Studio/start.sh").exists() else root.parent / "Studio"
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--keep", type=Path, help="New directory for an isolated project and log")
    parser.add_argument("studio", type=Path, default=default, nargs="?")
    args = parser.parse_args()
    if args.keep:
        args.keep.mkdir(mode=0o700)
        run_isolated(args.studio.resolve(), args.keep.resolve(), Path(__file__).resolve())
    else:
        with tempfile.TemporaryDirectory() as folder:
            run_isolated(args.studio.resolve(), Path(folder), Path(__file__).resolve())
