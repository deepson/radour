#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Проверка перемещения, обрезки и фейдов региона мышью в отдельном Xvfb.

Использует тот же изолированный профиль, Dummy и XTest, что и test_gui.py.
Координаты рассчитаны на стандартную тему, полосу имени и экран 1920×1080.
Каждый жест и шаг истории проверяется в сохранённой сессии.
"""
import argparse
import ctypes
from pathlib import Path
import tempfile
import time
import xml.etree.ElementTree as ET

SESSION = Path("/test/Studio/Studio.ardour")
ZOOM = 120
LEFT = 333
INITIAL = (12000, 96000, 12000, 64, 64)
# Target, edge, offset from edge (px), y, horizontal drag (px), expected
# (timeline position, length, source start, fade-in, fade-out) at 48 kHz.
GESTURES = [
    ("Волна",          "left",  267, 635, 160, (31200, 96000, 12000,    64,   64)),
    ("Нарастание",     "left",    5, 577, 100, (31200, 96000, 12000, 12600,   64)),
    ("Правый край",    "right",  -3, 635, -80, (31200, 86400, 12000, 12600,   64)),
    ("Полоса имени",   "left",   28, 688,  50, (37200, 80400, 18000, 12600,   64)),
    ("Затухание",      "right",  -5, 577, -70, (37200, 80400, 18000, 12600, 9000)),
    ("Левый край",     "left",    3, 635, -30, (33600, 84000, 14400, 12600, 9000)),
    ("Нижний левый",   "left",    5, 691,  25, (36600, 81000, 17400,  9600, 9000)),
    ("Нижний правый",  "right",  -5, 691, -20, (36600, 78600, 17400,  9600, 6600)),
]


def prepare():
    Path("/test/home/.config/dawlab9/ui_config").write_text(
        '<Ardour><UI><Option name="show-name-highlight" value="1"/></UI></Ardour>')
    # Keep both ends visible, with spare source audio at either end.
    xml = ET.parse(SESSION)
    ticks = int(xml.find("TempoMap").get("superclocks-per-second"))
    region = xml.find("Playlists/Playlist/Region")
    region.set("start", f"a{ticks // 4}")
    region.set("length", f"a{ticks * 2}@a{ticks // 4}")
    xml.write(SESSION, encoding="utf-8", xml_declaration=True)
    view = SESSION.parent / "instant.xml"
    xml = ET.parse(view)
    xml.find("Editor").attrib.update({"zoom": str(ZOOM), "mouse-mode": "MouseObject",
                                      "join-object-range": "0", "snap-mode": "SnapOff"})
    xml.write(view, encoding="utf-8", xml_declaration=True)


def state():
    xml = ET.parse(SESSION)
    ticks = int(xml.find("TempoMap").get("superclocks-per-second")) // 48000
    region, = xml.findall("Playlists/Playlist/Region")
    assert region.get("name") == "Этюд"
    assert xml.find("Playlists/Playlist[@name='Этюд.1']/Region") is region
    source = xml.find("Sources/Source[@name='Etude.wav']")
    assert region.get("source-0") == source.get("id") == region.get("master-source-0")
    assert region.get("fade-in-active") == region.get("fade-out-active") == "1"

    def samples(pos):
        assert pos.startswith("a")
        return int(pos[1:]) // ticks

    def fade(kind):
        node = region.find(kind + "/AutomationList/events")
        return samples(node.text.split()[-2])

    length, position = region.get("length").split("@")
    return samples(position), samples(length), samples(region.get("start")), fade("FadeIn"), fade("FadeOut")


def exercise(proc, x, xt, d, key):
    def move(px, py):
        xt.XTestFakeMotionEvent(d, -1, px, py, 0)
        x.XFlush(d)
        time.sleep(.04)

    def handle_pixels(px, py):
        image = x.XGetImage(d, x.XDefaultRootWindow(d), px - 2, py - 2, 5, 5,
                            ctypes.c_ulong(-1), 2)
        if not image:
            raise RuntimeError("Cannot observe fade handle")
        try:
            return ctypes.string_at(image.contents.data, 5 * 5 * 4)
        finally:
            x.XDestroyImage(image)

    def drag(px, py, dx, center):
        # AudioRegionView::entered shows and raises the handles. Jumping
        # directly from outside the right edge can select the underlying
        # frame instead. First enter the body, then observe the redraw.
        hidden = handle_pixels(px, py) if py in (577, 691) else None
        move(center, 635)
        if hidden is not None:
            deadline = time.monotonic() + 3
            while handle_pixels(px, py) == hidden:
                if time.monotonic() > deadline:
                    raise TimeoutError(f"Fade handle did not appear at {px}, {py}")
                time.sleep(.01)
        move(px, py)
        time.sleep(.12)
        xt.XTestFakeButtonEvent(d, 1, 1, 0)
        x.XFlush(d)
        time.sleep(.08)
        for step in range(1, 11):
            move(px + round(step * dx / 10), py)
        xt.XTestFakeButtonEvent(d, 1, 0, 0)
        x.XFlush(d)
        time.sleep(.2)
        move(1550, 790)

    def save(label, shortcut=None):
        if shortcut:
            key("Control_L+" + shortcut)
        before = SESSION.stat().st_mtime_ns
        key("Control_L+s")
        deadline = time.monotonic() + 3
        while SESSION.stat().st_mtime_ns == before:
            if time.monotonic() >= deadline:
                raise TimeoutError(f"{label} — Ctrl+S")
            time.sleep(.05)
        actual = state()
        print(label, actual, flush=True)
        return actual

    key("g")
    history = [save("Исходный регион")]
    assert history[0] == INITIAL
    previous = INITIAL
    for item, edge, offset, y, dx, target in GESTURES:
        position, length = history[-1][:2]
        x0 = LEFT + round((position + (length if edge == "right" else 0)) / ZOOM)
        drag(x0 + offset, y, dx, LEFT + round((position + length / 2) / ZOOM))
        actual = save(item)
        # Trims can round by a few samples. Allow half a pixel on edited
        # fields only. An unchanged field or restored state must match exactly.
        for i, wanted in enumerate(target):
            if wanted == previous[i]:
                assert actual[i] == history[-1][i], (item, history[-1], actual)
            else:
                assert abs(actual[i] - wanted) <= ZOOM // 2, (item, target, actual)
        history.append(actual)
        previous = target

    for expected in reversed(history[:-1]):
        actual = save("Undo", "z")
        assert actual == expected, (expected, actual)
    for expected in history[1:]:
        actual = save("Redo", "y")
        assert actual == expected, (expected, actual)
    key("Control_L+q")
    status = proc.wait(timeout=12)
    assert status == 0, status
    assert state() == history[-1]
    transactions = ET.parse(SESSION.with_suffix(".history")).findall("UndoTransaction")
    assert len(transactions) == len(GESTURES), len(transactions)
    print("PASS  Восемь жестов, полная отмена и повтор, сохранение и выход")


if __name__ == "__main__":
    from test_gui import run_isolated
    root = Path(__file__).resolve().parents[2]
    default = root/"local/Studio" if (root/"local/Studio/start.sh").exists() else root.parent/"Studio"
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--keep", type=Path, help="Новый каталог для временной сессии и журнала")
    parser.add_argument("studio", type=Path, default=default, nargs="?")
    args = parser.parse_args()
    if args.keep:
        args.keep.mkdir(mode=0o700)
        run_isolated(args.studio.resolve(), args.keep.resolve(), Path(__file__).resolve())
    else:
        with tempfile.TemporaryDirectory() as folder:
            run_isolated(args.studio.resolve(), Path(folder), Path(__file__).resolve())
