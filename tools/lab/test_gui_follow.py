#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Observe a paused cue jump inside test_gui's private Xvfb/Dummy setup."""
import argparse
import ctypes
from pathlib import Path
import tempfile
import time
import xml.etree.ElementTree as ET

SESSION = Path("/test/Studio/Studio.ardour")
STATE = SESSION.with_name("instant.xml")


def prepare():
    project = ET.parse(SESSION)
    project.find("Config/Option[@name='auto-play']").set("value", "0")
    project.write(SESSION, encoding="utf-8", xml_declaration=True)
    state = ET.parse(STATE)
    # 7.1 s lies just beyond the first page at 1920 x 1080.
    state.find("Editor").attrib.update({"zoom": "200", "left-frame": "0", "playhead": "0",
                                        "stationary-playhead": "0"})
    state.write(STATE, encoding="utf-8", xml_declaration=True)


def exercise(proc, x, xt, d, key):
    # Use the same playhead scanline as test_gui. Observe while the keys
    # are down, since the normal key() helper waits for all releases.
    root = x.XDefaultRootWindow(d)

    def cursor():
        image = x.XGetImage(d, root, 305, 140, 1610, 1, ctypes.c_ulong(-1), 2)
        assert image
        try:
            row = ctypes.string_at(image.contents.data, 1610 * 4)
            red = row.find(bytes((0, 0, 241)))
            return 305 + red // 4 if red >= 0 else None
        finally:
            x.XDestroyImage(image)

    xt.XTestFakeMotionEvent(d, -1, 193, 371, 0)  # Ника
    for down in (1, 0):
        xt.XTestFakeButtonEvent(d, 1, down, 40)
    xt.XTestFakeMotionEvent(d, -1, 1355, 678, 0)
    x.XFlush(d)
    time.sleep(.25)
    for _ in range(2):  # First two lines are on the initial page.
        key("Alt_L+Page_Down")
        time.sleep(.35)
    initial = cursor()
    assert initial is not None
    codes = [x.XKeysymToKeycode(d, x.XStringToKeysym(k)) for k in (b"Alt_L", b"Page_Down")]
    assert all(codes)
    for down, order in ((1, codes), (0, reversed(codes))):
        for code in order:
            xt.XTestFakeKeyEvent(d, code, down, 15)
    x.XFlush(d)
    positions = []
    deadline = time.monotonic() + 1
    while time.monotonic() < deadline:
        pos = cursor()
        if pos is not None and pos != initial and (not positions or positions[-1] != pos):
            positions.append(pos)
        time.sleep(.01)
    # When the destination comes into view, its stationary playhead should
    # approach the centre from the right over multiple distinct frames.
    assert len(positions) >= 3 and all(a > b for a, b in zip(positions, positions[1:])), positions
    key("Control_L+q")
    assert proc.wait(timeout=12) == 0
    editor = ET.parse(STATE).find("Editor")
    assert int(editor.get("playhead")) == 340800, editor.attrib
    assert int(editor.get("left-frame")) > 0 and int(editor.get("zoom")) == 200
    print("PASS  Ника · третья реплика · 7,1 с на паузе · позиции X", positions)


if __name__ == "__main__":
    from test_gui import run_isolated

    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("studio", type=Path, help="Path to the built Studio installation")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as folder:
        run_isolated(args.studio.resolve(), Path(folder), Path(__file__).resolve())
