#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Exercise the native cue journal and take badges with private Xvfb and Dummy.

Run python3 -B tools/lab/test_gui_journal.py [--keep NEW_DIR] [STUDIO].
Uses the deterministic 1920×1080 Russian UI from test_gui.py.
"""
import argparse
import base64
import csv
import ctypes
import os
from pathlib import Path
import tempfile
import time
import xml.etree.ElementTree as ET

SESSION = Path("/test/Studio/Studio.ardour")
STATE = SESSION.with_name("instant.xml")
ZOOM = 240  # 200 pixels per second at 48 kHz


def prepare():
    if __file__ != "/scenario.py" or Path.cwd() != Path("/test") or os.getenv("HOME") != "/test/home":
        raise RuntimeError("Run through test_gui.run_isolated")
    tree = ET.parse(SESSION)
    tree.find("Config/Option[@name='auto-play']").set("value", "0")
    track = tree.find("Routes/Route[@name='Ника']")
    tid = track.get("id")
    lane = "dub-lane-rtav " + tid
    ET.SubElement(tree.find("Extra/UI/GUIObjectState"), "Object", id=lane, **{"show-takes": "1"})

    # The first page contains 200 distinct, non-overlapping lines. Row 1 of
    # page 2 starts at 2.5 s. Searching PIN leaves only three rows on Ника.
    lines = ["[Events]", "Format: Start, End, Name, Text"]

    def cue(start, end, actor, text):
        def stamp(cs):
            return f"0:00:{cs // 100:02d}.{cs % 100:02d}"
        lines.append(f"Dialogue: {stamp(start)},{stamp(end)},{actor},{text}")

    for i in range(200):
        cue(i + 10, i + 11, "Ника", f"Строка {i+1}")
    cue(250, 400, "Ника", "PIN · Длинная")
    cue(280, 290, "Ян", "PIN · Другая роль")
    cue(300, 360, "Ника", "PIN · Вложенная")
    cue(450, 520, "Ника", "PIN · Отдельная")
    raw = ("\n".join(lines) + "\n").encode()
    SESSION.with_suffix(".ass").write_bytes(raw)
    doc = tree.find("Extra/DAWLabSubtitles")
    doc.set("source", str(SESSION.with_suffix(".ass")))
    doc.find("Chunk").text = base64.b64encode(raw).decode()
    for target in [doc, *doc.findall("Track")]:
        target.set("lead-ms", "0")

    # Both playlists use the synthetic mono WAV. One muted layer intersects
    # only the long line. The alternate playlist covers only the final line.
    ticks = int(tree.find("TempoMap").get("superclocks-per-second"))
    counter = int(tree.getroot().get("id-counter"))

    def uid():
        nonlocal counter
        counter += 1
        return str(counter)

    def region(pl, start, duration, muted):
        attrs = dict(tree.find("Playlists/Playlist[@name='Этюд.1']/Region").attrib)
        length = f"a{duration * ticks // 100}@a{start * ticks // 100}"
        attrs.update(id=uid(), name=f"Дубль {start}", length=length, muted=str(muted))
        ET.SubElement(pl, "Region", attrs)

    first = tree.find(f"Playlists/Playlist[@orig-track-id='{tid}']")
    region(first, 240, 180, 0)
    region(first, 265, 20, 1)
    second = ET.SubElement(tree.find("UnusedPlaylists"), "Playlist", dict(first.attrib))
    second.attrib.update(id=uid(), name="Ника.2")
    region(second, 450, 40, 0)
    tree.getroot().set("id-counter", str(counter))
    tree.write(SESSION, encoding="utf-8", xml_declaration=True)
    state = ET.parse(STATE)
    state.find("Editor").attrib.update({"zoom": str(ZOOM), "left-frame": "0", "playhead": "0",
                                        "follow-playhead": "0", "lab-smooth-follow": "0"})
    state.write(STATE, encoding="utf-8")


def exercise(proc, x, xt, d, key):
    root = x.XDefaultRootWindow(d)

    def move(px, py):
        xt.XTestFakeMotionEvent(d, -1, px, py, 0)
        x.XFlush(d)
        time.sleep(.05)

    def click(px, py, count=1):
        move(px, py)
        for _ in range(count):
            for down in (1, 0):
                xt.XTestFakeButtonEvent(d, 1, down, 0)
                x.XFlush(d)
                time.sleep(.05)

    def pixels(px, py, w, h):
        image = x.XGetImage(d, root, px, py, w, h, ctypes.c_ulong(-1), 2)
        assert image, "XGetImage failed"
        try:
            return ctypes.string_at(image.contents.data, w * h * 4)
        finally:
            x.XDestroyImage(image)

    def wait(observe, accepts, label):
        deadline = time.monotonic() + 3
        while True:
            value = observe()
            if accepts(value):
                return value
            if time.monotonic() > deadline or proc.poll() is not None:
                raise AssertionError(f"{label}: observed {value}")
            time.sleep(.04)

    def cursor():
        pos = pixels(305, 140, 1610, 1).find(bytes((0, 0, 241)))
        return 305 + pos // 4 if pos >= 0 else None

    origin = cursor()
    assert origin is not None

    def locate(cs):
        wanted = origin + cs * 480 // ZOOM
        wait(cursor, lambda pos: pos is not None and abs(pos - wanted) <= 1, f"Locate {cs/100}s, X={wanted}")

    def badges():
        # DubCanvas paints the count in lavender at the right edge of each
        # cue. Count only those glyph pixels, excluding white labels and
        # cyan borders. The three right edges are distinct despite overlap.
        result = []
        for end in (400, 360, 520):
            area = pixels(origin + end * 480 // ZOOM - 32, 395, 32, 65)
            glyph = [i for i, (b, g, r) in enumerate(zip(area[0::4], area[1::4], area[2::4]))
                     if b >= 150 and min(r, g) >= 100 and b - max(r, g) >= 23 and abs(r - g) < 23]
            result.append(tuple(i - glyph[0] for i in glyph))
        return tuple(result)

    def expect_takes(expected):
        observed = wait(badges, lambda masks: tuple(len(m) > 5 for m in masks) == expected, f"Badges {expected}")
        print("Canvas badge pixels", [len(m) for m in observed], flush=True)
        return observed

    def save(playlist, pattern):
        old = SESSION.stat().st_mtime_ns
        key("Control_L+s")
        wait(lambda: SESSION.exists() and SESSION.stat().st_mtime_ns, lambda t: t and t != old, "Save")
        tree = ET.parse(SESSION)
        track = tree.find("Routes/Route[@name='Ника']")
        assert track.get("audio-playlist") == playlist, track.attrib
        doc = tree.find("Extra/DAWLabSubtitles")
        targets = {t.get("id"): t.get("pattern") for t in doc.findall("Track")}
        assert len(targets) == 2 and targets.pop(track.get("id")) == pattern and list(targets.values()) == [""], targets
        assert base64.b64decode(doc.find("Chunk").text, validate=True) == SESSION.with_suffix(".ass").read_bytes()

    def journal():
        move(1355, 678)
        key("Alt_L+End")
        time.sleep(.35)

    def close():
        click(1666, 909)
        move(1355, 678)

    def row(number, expected):
        click(1100, 646 + (number - 1) * 22, 2)
        locate(expected)

    def export(button, target, home=False):
        assert not target.exists()
        click(button, 589)
        time.sleep(.45)
        if home:
            key("Alt_L+Home")
            time.sleep(.25)
        key("Return")
        wait(target.is_file, bool, f"Export {target}")
        return target

    tree = ET.parse(SESSION)
    first = tree.find("Routes/Route[@name='Ника']").get("audio-playlist")
    second = tree.find("UnusedPlaylists/Playlist[@name='Ника.2']").get("id")
    click(193, 371)
    initial = expect_takes((True, True, False))
    click(253, 341)  # Track playlist menu, ordered by playlist ID.
    key("Home")
    key("Down")
    key("Return")
    move(1500, 678)  # Keep the vertical edit cursor out of all three samples.
    alternate = expect_takes((False, False, True))
    # Two independent ×1 glyphs must match, while ×2 must be different.
    assert initial[0] != initial[1] == alternate[2], (initial, alternate)
    save(second, "")
    key("Control_L+z")
    assert expect_takes((True, True, False)) == initial
    save(first, "")
    print("PASS  Изменение плейлиста и Undo обновили счётчики на холсте", flush=True)

    journal()
    click(1614, 872)  # Page spin
    key("Up")
    # Exporting from the short second page must include the first 200
    # rows too. The project number skips the excluded Ян line.
    sheet = SESSION.parent / "Лист записи.csv"
    with export(1473, sheet).open(encoding="utf-8-sig", newline="") as stream:
        header, *rows = csv.reader(stream, strict=True)
    assert header == ["№", "№ в проекте", "Курсор", "Начало", "Конец", "Роль", "Реплика"]
    assert len(rows) == 203 and all(r[5] == "Ника" for r in rows)
    assert [int(r[0]) for r in rows] == list(range(1, 204))
    assert [int(r[1]) for r in rows] == [*range(1, 202), 203, 204]
    print("PASS  CSV со всех страниц, 203 строки одной роли", flush=True)
    row(1, 250)
    # Keep focus after each activation. The two sides of the page boundary
    # are 2.09 s and 2.50 s. Filtering out Ян makes the last cue 4.50 s.
    current = 250
    for shortcut, target in [("Up", 209), ("Down", 250), ("Control_L+End", 450),
                             ("Page_Up", 12), ("Page_Down", 450), ("Control_L+Home", 10)]:
        key(shortcut)
        locate(current)  # Browsing alone must not move transport.
        key("Return")
        locate(target)
        current = target
    print("PASS  Клавиатура, граница страницы, переходы по списку и Enter", flush=True)

    # In the search entry Ctrl+Home still edits text. Build "pin" by
    # prepending p, then enter the results before the debounce expires.
    key("Control_L+f")
    for letter in ("i", "n", "Control_L+Home", "p"):
        key(letter)
    key("Return")
    locate(10)
    key("Return")
    locate(250)
    key("Down")
    key("Return")
    locate(300)
    key("Control_L+f")
    key("Tab")  # Role search has the same path into the results.
    key("Return")
    key("Return")
    locate(250)
    subtitles = export(1517, Path.home() / "Реплики.srt", home=True).read_text(encoding="utf-8")
    assert subtitles == ("1\n00:00:02,500 --> 00:00:04,000\nPIN · Длинная\n\n"
                         "2\n00:00:03,000 --> 00:00:03,600\nPIN · Вложенная\n\n"
                         "3\n00:00:04,500 --> 00:00:05,200\nPIN · Отдельная\n\n"), subtitles
    print("PASS  SRT содержит только три найденные реплики с точным временем", flush=True)
    # Subsequent exports should retain the folder chosen for SRT.
    with export(1473, Path.home() / sheet.name).open(encoding="utf-8-sig", newline="") as stream:
        selected = list(csv.reader(stream, strict=True))
    assert selected == [header, *[[str(i), *r[1:]] for i, r in enumerate(rows[-3:], 1)]]
    print("PASS  Первая папка — сессия, следующий CSV сохранён в выбранной папке", flush=True)
    row(2, 300)
    click(1020, 909)  # Previous
    locate(250)
    click(1150, 909)  # Next
    locate(300)
    click(193, 537)  # Switch track with search still active.
    row(1, 280)
    click(193, 371)
    row(3, 450)
    print("PASS  Вторая страница, поиск, вложенные реплики и смена роли", flush=True)

    click(1150, 502)
    key("period")  # Allow every nonempty actor on the Ника track.
    key("Return")
    time.sleep(.2)
    row(2, 280)
    close()
    save(first, ".")
    key("Control_L+z")
    save(first, "")
    journal()
    row(2, 300)
    click(1300, 909)  # Select the nested line, not the longer overlap.
    close()
    key("Control_L+q")
    assert proc.wait(timeout=12) == 0
    editor = ET.parse(STATE).find("Editor")
    assert int(editor.get("playhead")) == 144000, editor.attrib
    span = editor.find("Selection/TimelineRange")
    ticks = int(tree.find("TempoMap").get("superclocks-per-second"))
    assert span is not None and span.get("start") == f"a{3*ticks}" and span.get("end") == f"a{36*ticks//10}", \
        ET.tostring(editor.find("Selection"))
    print("PASS  Regex, Undo, повторное открытие и диапазон 3,00–3,60 с")


if __name__ == "__main__":
    from test_gui import run_isolated

    root = Path(__file__).resolve().parents[2]
    default = root / "local/Studio" if (root / "local/Studio/start.sh").exists() else root.parent / "Studio"
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--keep", type=Path, help="New directory for the isolated session and log")
    parser.add_argument("studio", type=Path, default=default, nargs="?")
    args = parser.parse_args()
    if args.keep:
        args.keep.mkdir(mode=0o700)
        run_isolated(args.studio.resolve(), args.keep.resolve(), Path(__file__).resolve())
    else:
        with tempfile.TemporaryDirectory() as folder:
            run_isolated(args.studio.resolve(), Path(folder), Path(__file__).resolve())
