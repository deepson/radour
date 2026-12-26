#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Приёмка громкости выделения через XTest в изолированных Xvfb и Dummy.

Запуск из корня проекта: python3 -B tools/lab/test_gui_gain.py /путь/к/Studio
При сбое --keep оставляет синтетическую сессию, журнал и снимок экрана.
"""
import argparse
import ctypes as c
from dataclasses import dataclass
import math
from pathlib import Path
import subprocess
import tempfile
import time
import xml.etree.ElementTree as ET

SESSION = Path("/test/Studio/Studio.ardour")
HISTORY = SESSION.with_suffix(".history")
RATE = 48000
OFFSET, LENGTH = 12000, 96000
ZOOM, LEFT = 120, 333
FIRST, LAST = 24000, 72000
TRACK = "Этюд"
TITLE = "Громкость выделения"
AMP = "Processor[@type='amp']"
GAIN = AMP + "/Automation/AutomationList[@automation-id='gain']"
LEVEL = AMP + "/Controllable[@name='gaincontrol']"


def prepare():
    # The only fixture modifications happen before the editor starts.
    tree = ET.parse(SESSION)
    track, = tree.findall(f"Routes/Route[@name='{TRACK}']")
    track.find(LEVEL).set("value", "0.5")
    clip, = tree.findall(f"Playlists/Playlist[@orig-track-id='{track.get('id')}']/Region")
    ticks = int(tree.find("TempoMap").get("superclocks-per-second")) // RATE
    clip.set("start", f"a{ticks * OFFSET}")
    clip.set("length", f"a{ticks * LENGTH}@a{ticks * OFFSET}")
    tree.find("Config/Option[@name='auto-play']").set("value", "0")
    tree.write(SESSION, encoding="utf-8", xml_declaration=True)
    view = SESSION.parent / "instant.xml"
    tree = ET.parse(view)
    tree.find("Editor").attrib.update({"zoom": str(ZOOM), "mouse-mode": "MouseObject",
                                      "join-object-range": "0", "snap-mode": "SnapOff"})
    tree.write(view, encoding="utf-8", xml_declaration=True)


def samples(value, ticks):
    assert value.startswith("a"), value
    n, remainder = divmod(int(value[1:]), ticks)
    assert remainder == 0, (value, ticks)
    return n


def events(node, ticks):
    data = node.findtext("events", "").split()
    assert len(data) % 2 == 0, data
    return tuple((samples(t, ticks), float(v)) for t, v in zip(data[::2], data[1::2]))


@dataclass(frozen=True)
class Fixed:
    route: str
    clip: str
    source: str
    scale: str
    fades: tuple
    others: tuple
    gain_id: str
    interpolation: str
    ticks: int


@dataclass(frozen=True)
class State:
    active: bool
    envelope: tuple
    mode: str
    fader: tuple
    scalar: float
    fixed: Fixed


def read_state(path=SESSION):
    tree = ET.parse(path)
    ticks, remainder = divmod(int(tree.find("TempoMap").get("superclocks-per-second")), RATE)
    assert ticks and not remainder
    assert int(tree.getroot().get("sample-rate")) == RATE
    tempo, = tree.findall("TempoMap/Tempos/Tempo")
    assert tempo.get("type") == "Constant" and tempo.get("note-type") == "4" and float(tempo.get("npm")) == 120
    track, = tree.findall(f"Routes/Route[@name='{TRACK}']")
    clip, = tree.findall(f"Playlists/Playlist[@orig-track-id='{track.get('id')}']/Region")
    assert clip.get("length") == f"a{ticks * LENGTH}@a{ticks * OFFSET}"
    assert clip.get("start") == f"a{ticks * OFFSET}"
    assert clip.get("source-0") == clip.get("master-source-0") == tree.find("Sources/Source[@name='Etude.wav']").get("id")
    assert math.isclose(float(clip.get("scale-amplitude")), 0.4, abs_tol=1e-7)
    assert clip.get("fade-in-active") == clip.get("fade-out-active") == "1"
    assert clip.get("envelope-active") in ("0", "1")
    env = clip.find("Envelope")
    if env.get("default") == "yes":
        points = ((0, 1.), (LENGTH, 1.))
    else:
        curve, = env.findall("AutomationList[@automation-id='envelope']")
        points = events(curve, ticks)
    fader, = track.findall(GAIN)
    others = tuple((route.get("id"), ET.tostring(route.find(GAIN)), route.find(LEVEL).get("value"))
                   for route in tree.findall("Routes/Route") if route is not track and route.find(GAIN) is not None)
    fades = tuple(ET.tostring(child) for child in clip if "Fade" in child.tag)
    assert len(fades) >= 2
    fixed = Fixed(track.attrib["id"], clip.attrib["id"], clip.attrib["source-0"], clip.attrib["scale-amplitude"],
                  fades, others, fader.attrib["id"], fader.attrib["interpolation-style"], ticks)
    return State(clip.get("envelope-active") == "1", points, fader.attrib["state"],
                 events(fader, ticks), float(track.find(LEVEL).get("value")), fixed)


def check_curve(actual, span, db, attack, release, *, terminal=None):
    """Expected knots at 48 kHz. Region knots are local, fader knots absolute."""
    lo, hi = span
    base = 0.5
    if terminal is not None:
        lo, hi, base = lo - OFFSET, hi - OFFSET, 1.
    peak = base * 10 ** (db / 20)
    expected = [(lo, base), (lo + attack * 48, peak), (hi - release * 48, peak), (hi, base)]
    if terminal is not None:
        expected = [(0, 1.), *expected, (terminal, 1.)]
    assert len(actual) == len(expected), (actual, expected)
    for (pos, value), (wanted, level) in zip(actual, expected):
        assert pos == wanted and math.isclose(value, level, abs_tol=1e-12), (actual, expected)


def history(depth, state, path=HISTORY):
    transactions = ET.parse(path).findall("UndoTransaction") if path.exists() else []
    assert len(transactions) == depth, (len(transactions), depth)
    if not depth:
        return None
    # The drag can round to a nearby pixel. Get its exact independent bounds
    # from both selection mementos, then require sample-exact automation.
    route, ticks = state.fixed.route, state.fixed.ticks

    def selected(value):
        if value.startswith("b"):
            # This fixture has a constant 120 quarter notes/minute and 1920 PPQN.
            n, remainder = divmod(int(value[1:]) * RATE, 2 * 1920)
            assert not remainder, value
            return n
        return samples(value, ticks)

    spans = set()
    for transaction in transactions:
        selections = transaction.findall("MementoCommand/SelectionMemento/Selection")
        assert len(selections) == 2, ET.tostring(transaction)
        for selection in selections:
            assert [v.get("id") for v in selection.findall("StripableView")] == [route]
            r, = selection.findall("TimelineRange")
            spans.add((selected(r.get("start")), selected(r.get("end"))))
    (lo, hi), = spans
    assert abs(lo - FIRST) <= ZOOM and abs(hi - LAST) <= ZOOM, (lo, hi)
    return lo, hi


def windows(x, d):
    """Toplevel XIDs on the private Xvfb without a window manager."""
    root, parent, count = c.c_ulong(), c.c_ulong(), c.c_uint()
    ids = c.POINTER(c.c_ulong)()
    assert x.XQueryTree(d, x.XDefaultRootWindow(d), c.byref(root), c.byref(parent),
                        c.byref(ids), c.byref(count))
    try:
        return set(ids[:count.value])
    finally:
        x.XFree(ids)


def exercise(proc, x, xt, d, key):
    def wait_for(condition, label):
        limit = time.monotonic() + 5
        while time.monotonic() < limit and proc.poll() is None:
            result = condition()
            if result:
                return result
            time.sleep(.04)
        raise TimeoutError(f"{label}, editor status {proc.poll()}")

    def move(px, py):
        xt.XTestFakeMotionEvent(d, -1, px, py, 0)
        x.XFlush(d)
        time.sleep(.04)

    def select():
        key("r")
        move(LEFT + FIRST // ZOOM, 635)
        xt.XTestFakeButtonEvent(d, 1, 1, 0)
        x.XFlush(d)
        time.sleep(.08)
        for i in range(1, 11):
            move(LEFT + (FIRST + (LAST - FIRST) * i // 10) // ZOOM, 635)
        xt.XTestFakeButtonEvent(d, 1, 0, 0)
        x.XFlush(d)
        time.sleep(.18)
        move(960, 635)

    def dialog():
        old = windows(x, d)
        key("Control_L+Alt_L+g")

        def opened():
            for wid in windows(x, d) - old:
                info = subprocess.run(["xprop", "-id", hex(wid), "_NET_WM_NAME"],
                                      stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, timeout=1)
                if TITLE.encode() in info.stdout:
                    return wid

        return wait_for(opened, "Ctrl+Alt+G · окно громкости")

    def close(wid, action="Return"):
        key(action)
        wait_for(lambda: wid not in windows(x, d), "Закрытие диалога · " + action)
        time.sleep(.1)

    def fields(db, attack, release):
        for i, value in enumerate((db, attack, release)):
            if i:
                key("Tab")
            key("Control_L+a")
            for char in str(value):
                key("minus" if char == "-" else char)

    saves = 0

    def save(label, depth, shortcut=None, expected=None):
        nonlocal saves
        if shortcut:
            key("Control_L+" + shortcut)
            time.sleep(.12)
        previous = SESSION.stat().st_mtime_ns
        key("Control_L+s")
        wait_for(lambda: SESSION.exists() and SESSION.stat().st_mtime_ns != previous, label + " · Ctrl+S")
        saved = read_state()
        saves += 1
        print(label, saved.active, saved.envelope, saved.mode, saved.fader, saved.scalar, flush=True)
        if expected is not None:
            assert saved == expected, (label, saved, expected)
        span = history(depth, saved)
        return saved, span

    select()
    base, _ = save("Исходное состояние", 0)
    assert not base.active and not base.fader and base.mode in ("", "Off") and base.scalar == 0.5
    terminal = base.envelope[-1][0]
    assert terminal in (LENGTH - 1, LENGTH) and base.envelope == ((0, 1.), (terminal, 1.))

    wid = dialog()
    fields(-9, 7, 17)
    close(wid, "Escape")
    save("Esc · отмена введённых значений", 0, expected=base)

    def region(label, depth, db, attack, release, shortcut=None):
        actual, span = save(label, depth, shortcut)
        assert actual.active and actual.fixed == base.fixed
        assert (actual.mode, actual.fader, actual.scalar) == (base.mode, (), 0.5)
        check_curve(actual.envelope, span, db, attack, release, terminal=terminal)
        return actual

    raised = region("+1 дБ", 1, 1, 5, 5, "Alt_L+equal")
    neutral = region("−1 дБ", 2, 0, 5, 5, "Alt_L+minus")
    save("Undo −1", 1, "z", raised)
    save("Undo +1", 0, "z", base)
    save("Redo +1", 1, "y", raised)
    save("Redo −1", 2, "y", neutral)
    save("Undo −1", 1, "z", raised)
    save("Undo +1", 0, "z", base)

    wid = dialog()
    fields(-3, 17, 11)
    key("Tab")  # unity
    key("Tab")  # reset parameters
    key("space")
    time.sleep(.3)
    key("Shift_L+Tab")
    key("Shift_L+Tab")  # release
    close(wid)
    defaults = region("Параметры по умолчанию", 1, 1, 5, 5)
    assert defaults == raised
    save("Undo настроек по умолчанию", 0, "z", base)

    wid = dialog()
    fields(-6, 10, 20)
    close(wid)
    lowered = region("Регион · −6 дБ", 1, -6, 10, 20)
    save("Undo огибающей", 0, "z", base)
    save("Redo огибающей", 1, "Shift_L+z", lowered)

    wid = dialog()
    key("Tab")  # attack
    key("Tab")  # release
    key("Tab")  # unity
    key("space")
    close(wid)
    unity = region("Сброс огибающей к 0 дБ", 2, 0, 10, 20)
    save("Undo сброса", 1, "z", lowered)
    save("Redo сброса", 2, "y", unity)
    save("Возврат к −6 дБ", 1, "z", lowered)

    for action in ("Escape", "Return"):
        wid = dialog()
        key("Shift_L+Tab")  # target
        key("Down")         # track fader
        key("Tab")
        fields(3, 20, 10)
        close(wid, action)
        if action == "Escape":
            save("Esc · фейдер остаётся ручным", 1, expected=lowered)
    automated, span = save("Фейдер · +3 дБ", 2)
    assert automated.fixed == base.fixed and automated.active and automated.envelope == lowered.envelope
    assert automated.mode == "Play" and automated.scalar == 0.5
    check_curve(automated.fader, span, 3, 20, 10)
    save("Undo фейдера", 1, "z", lowered)
    save("Undo региона", 0, "z", base)
    save("Redo региона", 1, "y", lowered)
    save("Redo фейдера", 2, "y", automated)

    key("Control_L+q")
    status = proc.wait(timeout=12)
    assert status == 0 and saves == 25, (status, saves)
    assert read_state() == automated
    assert history(2, automated) == span
    first, second = ET.parse(HISTORY).findall("UndoTransaction")
    diff, = first.findall("StatefulDiffCommand[@type-name='ARDOUR::AudioRegion']")
    assert diff.get("obj-id") == base.fixed.clip
    assert diff.find("Changes/envelope-active").attrib == {"from": "0", "to": "1"}
    before, = first.findall("MementoUndoCommand/AutomationList[@automation-id='envelope']")
    assert events(before, base.fixed.ticks) == base.envelope
    after, = first.findall("MementoRedoCommand/AutomationList[@automation-id='envelope']")
    assert before.get("id") == after.get("id") and events(after, base.fixed.ticks) == automated.envelope
    before, after = second.findall("MementoCommand/AutomationList[@automation-id='gain']")
    assert before.get("id") == after.get("id") == base.fixed.gain_id
    assert before.get("state") == base.mode and events(before, base.fixed.ticks) == ()
    assert after.get("state") == "Play" and events(after, base.fixed.ticks) == automated.fader
    manual, = second.findall("MementoUndoCommand[@type-name='ARDOUR::DubGainUndo']")
    assert manual.get("obj-id") == base.fixed.route and float(manual.find("ManualGain").get("value")) == 0.5
    print("PASS  GTK · 25 сохранений, Esc, ±1 дБ, огибающая, сброс, фейдер, Undo/Redo, две транзакции и выход")


if __name__ == "__main__":
    from test_gui import run_isolated
    if not __debug__:
        raise RuntimeError("Run without -O so XML assertions are enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--keep", type=Path, help="Новый каталог для диагностики")
    parser.add_argument("studio", type=Path, help="Установка DAW Lab")
    args = parser.parse_args()
    if args.keep:
        args.keep.mkdir(mode=0o700)
        run_isolated(args.studio.resolve(), args.keep.resolve(), Path(__file__).resolve(), timeout=100)
    else:
        with tempfile.TemporaryDirectory() as folder:
            run_isolated(args.studio.resolve(), Path(folder), Path(__file__).resolve(), timeout=100)
