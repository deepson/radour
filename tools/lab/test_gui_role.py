#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Rename the selected track while the cue filter has an unapplied draft.

Use the isolated Xvfb, Dummy backend and synthetic ASS from test_gui.py.
The dialog must keep the draft, then navigate using the new track name
when the user erases the draft without clicking Apply.
"""
import argparse
import base64
import ctypes
from pathlib import Path
import tempfile
import time
import xml.etree.ElementTree as ET

SESSION = Path("/test/Studio/Studio.ardour")


def prepare():
    tree = ET.parse(SESSION)
    tree.find("Extra/DAWLabSubtitles").set("source", str(SESSION.with_suffix(".ass")))
    tree.find("Config/Option[@name='auto-play']").set("value", "0")
    tree.write(SESSION, encoding="utf-8", xml_declaration=True)


def subtitles(tree):
    node, = tree.findall("Extra/DAWLabSubtitles")
    data = b"".join(base64.b64decode(c.text, validate=True) for c in node.findall("Chunk"))
    tracks = {t.attrib["id"]: dict(t.attrib) for t in node.findall("Track")}
    assert len(tracks) == len(node.findall("Track"))
    return tracks, data


def exercise(proc, x, xt, d, key):
    # The dialog opens centred on the pointer, as in test_gui_undo.py.
    def move(px, py):
        xt.XTestFakeMotionEvent(d, -1, px, py, 0)
        x.XFlush(d)
        time.sleep(.06)

    def click(px, py, count=1):
        move(px, py)
        for _ in range(count):
            for down in (1, 0):
                xt.XTestFakeButtonEvent(d, 1, down, 0)
                x.XFlush(d)
                time.sleep(.05)

    def status():
        # Compare the status label, not a blinking entry cursor. Dirty and
        # clean messages have different text, independent of the row count.
        image = x.XGetImage(d, x.XDefaultRootWindow(d), 980, 582, 360, 16, ctypes.c_ulong(-1), 2)
        assert image, "Cannot read the cue dialog status"
        try:
            return ctypes.string_at(image.contents.data, 360 * 16 * 4)
        finally:
            x.XDestroyImage(image)

    tree = ET.parse(SESSION)
    track_id = tree.find("Routes/Route[@name='Ника']").attrib["id"]
    tracks, raw = subtitles(tree)
    assert tracks[track_id]["match"] == "1" and tracks[track_id]["pattern"] == ""
    assert tracks[track_id]["lead-ms"] == "2000" and tracks[track_id]["offset-ms"] == "0"
    assert raw == SESSION.with_suffix(".ass").read_bytes()

    click(193, 371)  # Select Ника, whose automatic filter initially matches three cues.
    move(1355, 678)
    key("Alt_L+End")
    time.sleep(.35)
    clean = status()
    click(1150, 502)
    key("period")
    time.sleep(.15)
    draft = status()
    assert draft != clean, "Typing a filter did not mark the dialog dirty"

    click(155, 316, 2)  # FloatingTextEntry over the selected track name.
    time.sleep(.2)
    key("Control_L+a")
    for letter in "voice":
        key(letter)
    key("Return")
    time.sleep(.3)
    assert status() == draft, "Renaming a track discarded the pending filter"
    click(1150, 502)
    key("End")
    key("BackSpace")
    time.sleep(.2)
    assert status() != draft, "The dialog did not reactivate after clearing the draft"

    # No actor named voice: the list now contains all six lines. Its third
    # line starts at 3.50 s. The stale three-line model jumps to 9.10 s.
    click(1100, 690, 2)
    time.sleep(.4)
    click(1666, 909)  # Close without Apply.
    move(1355, 678)
    previous = SESSION.stat().st_mtime_ns
    key("Control_L+s")
    deadline = time.monotonic() + 3
    while SESSION.stat().st_mtime_ns == previous:
        if time.monotonic() >= deadline:
            raise TimeoutError("Saving the renamed track")
        time.sleep(.05)
    saved = ET.parse(SESSION)
    route = saved.find(f"Routes/Route[@id='{track_id}']")
    assert route.get("name") == "voice", route.get("name")
    assert subtitles(saved) == (tracks, raw), "Draft modified track settings or the embedded ASS"
    key("Control_L+q")
    assert proc.wait(timeout=12) == 0
    editor = ET.parse(SESSION.parent / "instant.xml").find("Editor")
    playhead = int(editor.attrib["playhead"])
    assert playhead == 72000, f"Third cue: expected 72000, got {playhead} (stale filter: 340800)"
    print("PASS  Ника → voice, черновик сохранён, третья реплика с опережением ведёт на 1,5 с")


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
