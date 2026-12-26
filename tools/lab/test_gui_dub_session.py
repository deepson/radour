#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Rehearse, arm, capture one deliberate Dummy take and reopen the same project."""
import argparse
import base64
import os
from pathlib import Path
import runpy
import shutil
import tempfile
import time
import xml.etree.ElementTree as ET

SESSION = Path("/test/Studio/Studio.ardour")
PENDING = SESSION.with_suffix(".pending")
ASS = SESSION.parent / "zz.ass"
AUDIO = SESSION.parent / "interchange/Studio/audiofiles"
NIKA, YAN = 371, 537
ZOOM = 480  # 100 pixels/s at 48 kHz
LINES = """[Events]
Format: Start, End, Name, Text
Dialogue: 0:00:03.00,0:00:03.80,max,Готова?
Dialogue: 0:00:04.00,0:00:04.90,anna,Начинаем.
Dialogue: 0:00:06.00,0:00:07.20,max,Мотор!
Dialogue: 0:00:08.50,0:00:09.10,anna,Первая сцена.
Dialogue: 0:00:11.00,0:00:12.00,max,Ещё дубль.
Dialogue: 0:00:13.00,0:00:14.00,anna,Поехали!
""".encode()


def prepare():
    if __file__ != "/scenario.py" or Path.cwd() != Path("/test") or os.getenv("HOME") != "/test/home":
        raise RuntimeError("Run via the isolated Xvfb/Dummy launcher")
    tree = ET.parse(SESSION)
    tree.find("Extra/DAWLabSubtitles").set("source", str(SESSION.with_suffix(".ass")))
    for option in ("auto-play", "auto-return"):
        tree.find(f"Config/Option[@name='{option}']").set("value", "0")
    tree.write(SESSION, encoding="utf-8", xml_declaration=True)
    ASS.write_bytes(LINES)
    state = SESSION.with_name("instant.xml")
    xml = ET.parse(state)
    xml.find("Editor").attrib.update({"zoom": str(ZOOM), "left-frame": "0", "playhead": "0",
                                      "follow-playhead": "0", "lab-smooth-follow": "0"})
    xml.write(state, encoding="utf-8")


def settings(tree, auto=False, second=True):
    doc, = tree.findall("Extra/DAWLabSubtitles")
    assert doc.get("source") == str(ASS), doc.attrib
    assert b"".join(base64.b64decode(c.text, validate=True) for c in doc.findall("Chunk")) == LINES
    routes = {r.get("id"): r.get("name") for r in tree.findall("Routes/Route")}
    got = [(routes[t.get("id")], t.get("pattern"), t.get("lead-ms")) for t in doc.findall("Track")]
    assert sorted(got) == [("Ника", "^anna$", "1000"), ("Ян", "^max$" if second else "", "2000")], got
    assert tree.find("Config/Option[@name='auto-play']").get("value") == str(int(auto))
    return doc.attrib["revision"]


def regions(tree, actor):
    pid = tree.find(f"Routes/Route[@name='{actor}']").get("audio-playlist")
    return tree.findall(f"Playlists/Playlist[@id='{pid}']/Region")


def ready_tracks(tree):
    return [r.get("name") for r in tree.findall("Routes/Route")
            if r.find("Controllable[@name='rec-enable'][@value='1']") is not None]


def take(tree):
    assert not ready_tracks(tree)
    assert not regions(tree, "Ян")
    item, = regions(tree, "Ника")
    source, = tree.findall("Sources/Source[@captured-for='Ника']")
    assert item.get("source-0") == source.get("id")
    path = AUDIO / source.get("name")
    assert path.suffix.lower() == ".wav" and path.stat().st_size > 8192, path
    with path.open("rb") as stream:
        assert stream.read(12)[8:12] == b"WAVE"
    ticks = int(tree.find("TempoMap").get("superclocks-per-second"))
    duration, start = [int(s[1:]) for s in item.get("length").split("@")]
    assert start == 3 * ticks and start + duration > 4 * ticks, (start, duration, ticks)
    return item.get("id"), item.get("length"), source.get("id"), path, path.stat().st_size


def exercise(proc, x, xt, d, key):
    # Reuse the X11 and relaunch helpers from the isolated mixer test.
    ui = runpy.run_path("/test/test_gui_inserts.py")["Mixer"](proc, x, xt, d, key, legacy=False)

    def cursor():
        pos = ui.pixels(305, 140, 1610, 1).find(bytes((0, 0, 241)))
        return 305 + pos // 4 if pos >= 0 else None

    origin = cursor()
    assert origin is not None

    def parked(cs, seconds=.25):
        x0 = origin + cs
        ui.wait(lambda: cursor() in range(x0 - 1, x0 + 2), f"locate {cs} cs")
        end = time.monotonic() + seconds
        while time.monotonic() < end:
            p = cursor()
            assert p is not None and abs(p - x0) <= 1, f"Unexpected motion at {cs} cs: {p} vs {x0}"
            time.sleep(.025)

    def moving(start, distance):
        ui.wait(lambda: cursor() in range(origin + start, origin + start + 40), f"start {start} cs")
        samples = []
        end = time.monotonic() + 4
        while time.monotonic() < end:
            pos = cursor()
            if pos is not None and (not samples or pos > samples[-1]):
                samples.append(pos)
                if len(samples) >= 5 and pos - samples[0] >= distance:
                    return
            time.sleep(.025)
        raise AssertionError(f"Expected motion from {start} cs: {samples}")

    def open_dialog(y):
        ui.click(193, y)
        ui.move(1355, 678)
        key("Alt_L+End")
        time.sleep(.3)

    def apply():
        ui.click(1698, 589)
        ui.click(1666, 909)
        ui.move(1355, 678)

    def assign(y, actor):
        open_dialog(y)
        ui.click(1150, 502)
        for letter in ("Shift_L+6", *actor, "Shift_L+4"):
            key(letter)
        if y == NIKA:
            ui.click(1077, 559)
            for _ in range(10):
                key("Down")
        apply()

    def next_line(y, target):
        ui.click(193, y)
        key("Alt_L+Page_Down")
        parked(target)

    open_dialog(NIKA)
    ui.click(1237, 444)
    key("End")
    key("Return")
    ui.click(1300, 474)
    time.sleep(.45)
    ui.click(1430, 699)  # zz.ass sorts after Studio.ass
    ui.click(1633, 900)
    time.sleep(.45)
    apply()
    assign(NIKA, "anna")
    first = settings(ui.save(), second=False)
    assign(YAN, "max")
    both = settings(ui.save())
    assert first != both
    key("Control_L+z")
    assert settings(ui.save(), second=False) == first
    key("Control_L+y")
    assert settings(ui.save()) == both
    print("PASS  GUI import, two filters, separate lead-ins, Undo and Redo", flush=True)

    next_line(NIKA, 300)  # 4 - 1
    next_line(YAN, 100)   # 3 - 2
    key("Alt_L+Page_Down")
    parked(400)           # 6 - 2, skipping anna at 4
    ui.click(193, NIKA)
    key("Control_L+7")  # Transport/ToggleAutoPlay
    assert settings(ui.save(), auto=True) == both
    print("PASS  stopped navigation with Auto Play off, then enabled by Ctrl+7", flush=True)

    def media():
        return {p.name: p.stat().st_size for p in AUDIO.iterdir() if p.stat().st_size > 8192}

    before = media()
    ui.click(252, 316)  # track record enable
    ui.move(1355, 678)
    assert not PENDING.exists()
    key("Shift_L+r")    # global Record, no roll
    ui.wait(PENDING.exists, "Record Arm recovery snapshot")
    armed = ET.parse(PENDING)
    assert settings(armed, auto=True) == both
    assert ready_tracks(armed) == ["Ника"]
    assert not regions(armed, "Ника")
    key("Alt_L+Insert")
    parked(400, .35)
    key("Alt_L+Page_Down")
    parked(400, .75)
    assert before == media(), "Cue navigation recorded audio"
    key("Shift_L+r")
    key("Alt_L+Page_Down")
    moving(750, 30)  # 8.50 - 1, cursor survived the refused navigation
    key("space")
    time.sleep(.25)
    rehearsal = ui.save()
    assert ready_tracks(rehearsal) == ["Ника"]
    assert not regions(rehearsal, "Ника") and not regions(rehearsal, "Ян")
    assert before == media(), "Track-only arm recorded during Auto Play"
    print("PASS  armed transport refused locate, then Auto Play rolled without capture", flush=True)

    key("Control_L+7")
    key("Alt_L+Page_Up")
    parked(300)
    key("Shift_L+space")  # only explicit record-roll should create the take
    moving(300, 226)  # Stop well past the end of the selected line.
    key("space")
    ui.wait(lambda: PENDING.exists() and regions(ET.parse(PENDING), "Ника"), "capture committed")
    ui.click(252, 316)
    saved = ui.save()
    assert settings(saved) == both
    recorded = take(saved)
    assert media() == {**before, recorded[3].name: recorded[4]}
    print("PASS  one explicit Dummy take from 3 s across the 4 s cue", recorded, flush=True)

    ui.click(193, NIKA)
    ui.move(1355, 678)
    key("Alt_L+Insert")
    parked(300)
    ui.click(193, YAN)
    ui.move(1355, 678)
    key("Alt_L+Insert")
    parked(400)
    assert take(ui.save()) == recorded
    print("PASS  repeat after take, separate track anchors and no extra WAV", flush=True)

    ASS.rename(ASS.with_suffix(".away"))
    try:
        ui.reopen()
        key("Home")
        parked(0)
        key("Alt_L+Insert")
        parked(0)
        next_line(NIKA, 300)
        next_line(YAN, 100)
        final = ui.save()
        assert settings(final) == both and take(final) == recorded
        ui.close()
        assert take(ET.parse(SESSION)) == recorded
        print("PASS  clean reopen without external ASS, same filters, take and source IDs")
    finally:
        if ui.proc.poll() is None:
            ui.proc.terminate()
            ui.proc.wait(timeout=10)


if __name__ == "__main__":
    from test_gui import run_isolated

    here = Path(__file__).resolve()
    root = here.parents[2]
    default = root / "local/Studio" if (root / "local/Studio/start.sh").exists() else root.parent / "Studio"
    parser = argparse.ArgumentParser(description=__doc__)
    if not __debug__:
        parser.error("Assertions required")
    parser.add_argument("--keep", type=Path, help="New directory for an isolated project and logs")
    parser.add_argument("studio", type=Path, default=default, nargs="?")
    args = parser.parse_args()

    def run(folder):
        helper = here.with_name("test_gui_inserts.py")
        shutil.copyfile(helper, folder / helper.name)
        run_isolated(args.studio.resolve(), folder, here, timeout=100)

    if args.keep:
        args.keep.mkdir(mode=0o700)
        run(args.keep.resolve())
    else:
        with tempfile.TemporaryDirectory() as folder:
            run(Path(folder))
