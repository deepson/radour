#!/usr/bin/env python3
"""Check cue undo/redo via XTest, private Xvfb, Dummy and a disposable project."""
# SPDX-License-Identifier: GPL-3.0-or-later
import argparse
import base64
import copy
from pathlib import Path
import tempfile
import time
import xml.etree.ElementTree as ET

SESSION = Path("/test/Studio/Studio.ardour")
ORIGINAL = SESSION.with_suffix(".ass")
OTHER = SESSION.parent / "zz.srt"
TEXT = "1\n00:00:02,300 --> 00:00:04,000\nДругая запись 🎬\n".encode()


def prepare():
    # The demo's original absolute path is outside the private mount namespace.
    tree = ET.parse(SESSION)
    tree.find("Extra/DAWLabSubtitles").set("source", str(ORIGINAL))
    tree.write(SESSION, encoding="utf-8", xml_declaration=True)
    OTHER.write_bytes(TEXT)


def state(path):
    tree = ET.parse(path)
    entries = tree.findall("Extra/DAWLabSubtitles")
    assert len(entries) == 1, f"Expected one subtitle node, found {len(entries)}"
    node = entries[0]
    tracks = {r.get("id"): r.get("name") for r in tree.findall("Routes/Route")}
    overrides = {tracks[item.get("id")]: dict(item.attrib) for item in node.findall("Track")}
    assert len(overrides) == len(node.findall("Track")), "Duplicate subtitle override"
    raw = b"".join(base64.b64decode(chunk.text, validate=True) for chunk in node.findall("Chunk"))
    attrs = dict(node.attrib)
    stamps = (attrs.pop("revision", None), attrs.pop("document-id", None))
    return attrs, overrides, raw, stamps


def exercise(proc, x, xt, display, key):
    # The same 1920x1080 Xvfb display and Russian locale as test_gui.py.
    # Place the pointer at the same spot before opening the 780x520 dialog.
    def move(px, py):
        xt.XTestFakeMotionEvent(display, -1, px, py, 0)
        x.XFlush(display)
        time.sleep(.06)

    def click(px, py):
        move(px, py)
        for down in (1, 0):
            xt.XTestFakeButtonEvent(display, 1, down, 0)
            x.XFlush(display)
            time.sleep(.06)

    def dialog(y):
        click(193, y)
        move(1355, 678)
        key("Alt_L+End")
        time.sleep(.3)

    def close(button):
        click(button, 589)
        time.sleep(.12)
        click(1666, 909)
        move(1355, 678)

    def check(label, expected, shortcut=None):
        if shortcut:
            key("Control_L+" + shortcut)
            time.sleep(.12)
        previous = SESSION.stat().st_mtime_ns
        key("Control_L+s")
        deadline = time.monotonic() + 2
        while time.monotonic() < deadline:
            if SESSION.exists() and SESSION.stat().st_mtime_ns != previous:
                break
            time.sleep(.04)
        actual = state(SESSION)
        assert actual[:2] == expected[:2], (label, actual[:2], expected[:2])
        assert actual[2] == expected[2], f"{label}: embedded document differs"
        assert SESSION.stat().st_mtime_ns != previous, f"{label}: no session save"
        if shortcut:
            assert actual[3] == expected[3], (label, actual[3], expected[3])
        print("PASS ", label, flush=True)
        return actual

    original = state(SESSION)
    assert original[2] == ORIGINAL.read_bytes()
    assert set(original[1]) == {"Ника", "Ян"}
    apply, remove = 1698, 1633

    dialog(371)  # Ника
    click(1150, 502)
    key("period")
    click(1077, 559)
    key("Up")
    close(apply)
    first = copy.deepcopy(original)
    first[1]["Ника"].update({"pattern": ".", "lead-ms": "2100"})
    first = check("Ника · фильтр и опережение", first)
    check("Undo · исходные настройки", original, "z")
    check("Redo · фильтр первой дорожки", first, "y")
    assert first[3][0] and first[3][1] == original[3][1]

    dialog(537)  # Ян
    click(1150, 502)
    for _ in range(3):
        key("period")
    click(1137, 530)
    close(apply)
    both = copy.deepcopy(first)
    both[1]["Ян"].update({"pattern": "...", "visible": "0"})
    both = check("Ян · независимый фильтр и видимость", both)
    assert both[3][0] != first[3][0] and both[3][1] == first[3][1]
    check("Undo · настройки первой дорожки сохранены", first, "z")
    check("Redo · обе дорожки", both, "y")

    dialog(537)
    close(remove)
    inherited = copy.deepcopy(both)
    del inherited[1]["Ян"]
    inherited = check("Ян · наследование настроек проекта", inherited)
    check("Undo · возвращён фильтр второй дорожки", both, "z")
    check("Redo · наследование", inherited, "y")
    check("Undo · обе дорожки перед настройкой проекта", both, "z")

    def project():
        dialog(371)
        click(1237, 444)
        key("End")
        key("Return")
        time.sleep(.2)

    project()
    click(985, 530)   # match
    click(1137, 530)  # visible
    click(1305, 530)  # lane
    click(1260, 559)  # offset
    key("Up")
    close(apply)
    configured = copy.deepcopy(both)
    configured[0].update({"match": "0", "visible": "1", "lane": "1", "offset-ms": "1"})
    configured = check("Проект · настройки без изменения дорожек", configured)
    check("Undo · настройки проекта", both, "z")
    check("Redo · настройки проекта", configured, "y")

    project()
    click(1300, 474)
    time.sleep(.4)
    # In the clean profile folders precede files. zz.srt sorts after Studio.ass.
    click(1430, 699)  # zz.srt
    click(1633, 900)  # Открыть
    time.sleep(.5)
    close(apply)
    replaced = ({**configured[0], "source": str(OTHER)}, configured[1], TEXT)
    replaced = check("Проект · смена ASS на SRT", replaced)

    assert replaced[3][1] and replaced[3][1] != both[3][1]
    # Move both originals out of reach. Undo and redo must use embedded bytes.
    for source in (ORIGINAL, OTHER):
        source.rename(source.with_suffix(".moved"))
    check("Undo · прежний ASS без исходника", configured, "z")
    check("Redo · новый SRT без исходника", replaced, "y")
    project()
    close(remove)
    empty = ({"version": "1"}, {}, b"")
    empty = check("Проект · удаление документа", empty)
    check("Undo · документ и обе дорожки", replaced, "z")
    check("Redo · удаление документа", empty, "y")
    check("Undo · финальное восстановление", replaced, "z")
    key("Control_L+q")
    assert proc.wait(timeout=12) == 0
    assert state(SESSION) == replaced, "Unexpected XML after exiting the editor"
    print("PASS  Extra/DAWLabSubtitles · сохранение и выход")

    # Undoing a removal before a new edit must leave only the surviving branch.
    commands = ET.parse(SESSION.with_suffix(".history")).findall("UndoTransaction/DAWLabSubtitleCommand")
    revisions = [s[3][0] for s in (first, both, configured, replaced)]
    assert [cmd.get("expected") for cmd in commands] == revisions
    assert [cmd.get("settings-only") for cmd in commands] == ["1", "1", "1", "0"]
    assert not any(cmd.findall("DAWLabSubtitles/Chunk") for cmd in commands[:-1])
    chunks = commands[-1].findall("DAWLabSubtitles/Chunk")
    assert b"".join(base64.b64decode(c.text, validate=True) for c in chunks) == original[2]
    print("PASS  Studio.history · четыре изменения и одна копия исходного ASS")


if __name__ == "__main__":
    from test_gui import run_isolated

    root = Path(__file__).resolve().parents[2]
    default = root/"local/Studio" if (root/"local/Studio/start.sh").exists() else root.parent/"Studio"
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
