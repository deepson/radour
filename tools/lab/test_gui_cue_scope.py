#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Verify SRT role and project navigation with overlapping lines in private Xvfb."""
import argparse
import base64
import csv
import os
from pathlib import Path
import runpy
import shutil
import tempfile
import time
import xml.etree.ElementTree as ET

SESSION = Path("/test/Studio/Studio.ardour")
STATE = SESSION.with_name("instant.xml")
SRT = SESSION.with_name("zz.srt")
LINES = [
    (40, 240, "Ника: Первая"),
    (80, 130, "Ян: Раньше отступа"),
    (140, 190, "Ян: Ещё одна"),
    (320, 720, "<i>Ника: Длинная</i>"),
    (400, 500, "Ян: Вместе"),
    (400, 550, "Ника: Дубль А"),
    (400, 620, "Ника: Дубль Б"),
    (800, 900, "Без роли\r\nвторая строка"),
    (1000, 1070, "Ян: За кадром"),
    (1150, 1250, "Ника: Последняя"),
]


def prepare():
    if __file__ != "/scenario.py" or Path.cwd() != Path("/test") or os.getenv("HOME") != "/test/home":
        raise RuntimeError("Run via the disposable Xvfb/Dummy launcher")

    def stamp(cs):
        return f"00:00:{cs // 100:02d},{cs % 100:02d}0"

    text = "".join(f"{i}\r\n{stamp(a)} --> {stamp(b)}\r\n{s}\r\n\r\n"
                   for i, (a, b, s) in enumerate(LINES, 1))
    SRT.write_bytes(text.encode("utf-8-sig"))
    tree = ET.parse(SESSION)
    tree.find("Config/Option[@name='auto-play']").set("value", "0")
    doc = tree.find("Extra/DAWLabSubtitles")
    doc.set("source", str(SESSION.with_suffix(".ass")))
    # Distinguish an invisible caption overlay from an entire hidden audio track.
    nika = tree.find("Routes/Route[@name='Ника']").get("id")
    doc.find(f"Track[@id='{nika}']").attrib.update({"lead-ms": "1000", "visible": "0"})
    info = tree.find("Routes/Route[@name='Ян']/PresentationInfo")
    info.set("flags", info.get("flags") + ",Hidden")
    tree.write(SESSION, encoding="utf-8", xml_declaration=True)
    state = ET.parse(STATE)
    state.find("Editor").attrib.update({"zoom": "480", "left-frame": "0", "playhead": "0",
                                        "follow-playhead": "0", "lab-smooth-follow": "0"})
    state.write(STATE, encoding="utf-8")


def exercise(proc, x, xt, d, key):
    ui = runpy.run_path("/test/test_gui_inserts.py")["Mixer"](proc, x, xt, d, key, legacy=False)

    def cursor():
        # Sample the line below the red handles drawn for the time selection.
        offset = ui.pixels(305, 160, 1610, 1).find(bytes((0, 0, 241)))
        return 305 + offset // 4 if offset >= 0 else None

    origin = cursor()
    assert origin is not None

    def parked(cs, event):
        # 48 kHz at 480 samples/pixel. Repeated destinations must stay parked.
        def reached():
            return cursor() in range(origin + cs - 1, origin + cs + 2)

        try:
            ui.wait(reached, f"{event}: {cs} cs")
        except TimeoutError:
            raise AssertionError(f"{event}: expected x={origin+cs}, actual x={cursor()}")
        time.sleep(.09)
        assert reached(), (event, cs, cursor())

    def scope(project):
        ui.click(1237, 444)
        key("End" if project else "Home")
        key("Return")
        time.sleep(.25)

    def row(number, cs):
        ui.move(1100, 646 + 22 * (number - 1))
        for state in (1, 0, 1, 0):
            ui.button(state)
        parked(cs, f"journal row {number}")

    def sheet():
        path = SESSION.with_name("Лист записи.csv")
        assert not path.exists()
        ui.click(1473, 589)
        time.sleep(.45)
        key("Return")
        ui.wait(path.is_file, "CSV export")
        with path.open(encoding="utf-8-sig", newline="") as stream:
            header, *rows = csv.reader(stream, strict=True)
        assert header[1] == "№ в проекте"
        path.rename(path.with_name(f"scope-{len(rows)}.csv"))
        return rows

    def moves(project, positions, reverse=False):
        shortcut = ("Control_L+" if project else "") + ("Alt_L+Page_Up" if reverse else "Alt_L+Page_Down")
        for i, cs in enumerate(positions, 1):
            key(shortcut)
            parked(cs, f"{shortcut} step {i}")

    def seek(cs):
        ui.click(origin + cs, 141)  # manual locate on the BBT ruler
        ui.move(1355, 678)
        parked(cs, "manual locate")

    ui.click(193, 371)
    ui.move(1355, 678)
    key("Alt_L+End")
    time.sleep(.35)
    scope(True)
    ui.click(1300, 474)
    time.sleep(.45)
    ui.click(1430, 699)
    ui.click(1633, 900)
    time.sleep(.45)
    ui.click(1698, 589)
    time.sleep(.25)
    project = sheet()
    assert [int(r[1]) for r in project] == list(range(1, 11)), project
    assert [r[5] for r in project] == ["Ника", "Ян", "Ян", "Ника", "Ян", "Ника", "Ника", "", "Ян", "Ника"]
    assert [r[6] for r in project[4:7]] == [line[2] for line in LINES[4:7]]
    assert project[3][6] == "Ника: Длинная"
    assert project[7][6].splitlines() == ["Без роли", "вторая строка"]
    row(4, 120)
    scope(False)
    assert [int(r[1]) for r in sheet()] == [1, 4, 6, 7, 10]
    row(2, 220)
    ui.click(1666, 909)
    ui.move(1355, 678)
    tree = ui.save()
    doc = tree.find("Extra/DAWLabSubtitles")
    assert doc.get("source") == str(SRT)
    assert b"".join(base64.b64decode(c.text, validate=True) for c in doc.findall("Chunk")) == SRT.read_bytes()
    assert "Hidden" in tree.find("Routes/Route[@name='Ян']/PresentationInfo").get("flags").split(",")
    nika = tree.find("Routes/Route[@name='Ника']").get("id")
    assert doc.find(f"Track[@id='{nika}']").get("visible") == "0"
    assert all(t.get("pattern") == "" for t in doc.findall("Track"))
    print("PASS  imported SRT, project and active journal scope, hidden track, invisible captions", flush=True)

    if Path("check-manual-locate").exists():
        # The retained cue covers 3.20–7.20. Both nested cues at 4.00
        # have ended. The next matching start is 11.50 (lead-in 1 s).
        seek(660)
        key("Alt_L+Page_Down")
        ui.wait(lambda: cursor() in range(origin + 299, origin + 302) or
                cursor() in range(origin + 1049, origin + 1052), "manual re-anchor inside a long cue")
        if cursor() in range(origin + 299, origin + 302):
            parked(300, "stale cue")
            ui.close()
            Path("stale-cue").touch()
        else:
            parked(1050, "next cue after 6.60 s")
            ui.close()
            print("PASS  manual locate 6.60 s, next cue 11.50 s, transport 10.50 s")
        return

    key("Home")
    parked(0, "Home")
    moves(False, [0, 220, 300, 300, 1050, 1050])
    moves(False, [300, 300, 220, 0, 0], reverse=True)
    print("PASS  local lead-in, overlapping lines, identical starts and no wrap", flush=True)

    moves(True, [0, 0, 0, 120, 200, 200, 200, 600, 800, 950, 950])
    seek(760)
    moves(True, [600])
    key("Home")
    parked(0, "Home")
    # Этюд has no matching SRT actor, so the empty filter shows all roles.
    ui.click(193, 490)
    moves(False, [0, 0, 0, 120, 200])
    print("PASS  independent project cursor, manual re-anchor and unmatched track fallback", flush=True)

    seek(520)
    key("Control_L+Alt_L+Home")
    parked(520, "range only")
    ui.close()
    editor = ET.parse(STATE).find("Editor")
    assert abs(int(editor.get("playhead")) - 249600) <= 480, editor.attrib
    ticks = int(tree.find("TempoMap").get("superclocks-per-second"))
    span = editor.find("Selection/TimelineRange")
    assert span is not None and span.get("start") == f"a{4*ticks}" and span.get("end") == f"a{62*ticks//10}", \
        ET.tostring(editor.find("Selection"))
    print("PASS  at 5.2 s, project range selected the last matching overlap [4.0, 6.2)")


if __name__ == "__main__":
    from test_gui import run_isolated

    here = Path(__file__).resolve()
    root = here.parents[2]
    default = root / "local/Studio" if (root / "local/Studio/start.sh").exists() else root.parent / "Studio"
    parser = argparse.ArgumentParser(description=__doc__)
    if not __debug__:
        parser.error("Assertions required")
    parser.add_argument("--keep", type=Path, help="New directory for an isolated project and logs")
    parser.add_argument("--check-manual-locate", action="store_true",
                        help="Probe next after seeking inside the current cue. Exit 3 on the stale cursor.")
    parser.add_argument("studio", type=Path, default=default, nargs="?")
    args = parser.parse_args()

    def run(folder):
        helper = here.with_name("test_gui_inserts.py")
        shutil.copyfile(helper, folder / helper.name)
        if args.check_manual_locate:
            (folder / "check-manual-locate").touch()
        run_isolated(args.studio.resolve(), folder, here, timeout=100)
        if (folder / "stale-cue").exists():
            print("FAIL  manual locate 6.60 s, expected next at 10.50 s, observed 3.00 s")
            raise SystemExit(3)

    if args.keep:
        args.keep.mkdir(mode=0o700)
        run(args.keep.resolve())
    else:
        with tempfile.TemporaryDirectory() as folder:
            run(Path(folder))
