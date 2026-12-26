# SPDX-License-Identifier: GPL-3.0-or-later
"""Private Xvfb only. Run test_large.py from the host."""
import base64
from collections import defaultdict
import csv
import ctypes as c
import os
from pathlib import Path
import statistics
import sys
import time
import xml.etree.ElementTree as ET

if (__file__ != "/scenario.py" or Path.cwd() != Path("/test") or os.getenv("HOME") != "/test/home"
        or not os.environ.get("DISPLAY", "").startswith(":") or Path("/dev/snd").exists()):
    raise RuntimeError("Requires the private Xvfb/Dummy launcher")

sys.path.insert(0, "/")
import helper as qa

NIKA, YAN = qa.ROLES
ROWS = 10000
DEPTH = 20  # Clean profile, 16 edits, 4 captures, then another 4 edits.
HISTORY = qa.SESSION.with_suffix(".history")


def document():
    def stamp(cs):
        return f"{cs//360000}:{cs//6000%60:02}:{cs//100%60:02}.{cs%100:02}"

    lines = ["[Script Info]", "Title: Длинная серия", "[Events]",
             "Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text"]
    for i in range(ROWS):
        start = 200 + 50 * i
        role = qa.ROLES[i % 2]
        text = ("Три трубы трубят в тумане.", "Шесть шустрых шмелей.")[i % 2]
        lines.append(f"Dialogue: 0,{stamp(start)},{stamp(start+75)},Default,{role},0,0,0,,{i+1:05} {text}")
    return ("\n".join(lines) + "\n").encode()


class Screen(qa.Screen):
    def tap(self, combo):
        codes = [self.x.XKeysymToKeycode(self.d, self.x.XStringToKeysym(k.encode())) for k in combo.split("+")]
        assert all(codes)
        for down, order in ((1, codes), (0, reversed(codes))):
            for code in order:
                self.xt.XTestFakeKeyEvent(self.d, code, down, 0)
        self.x.XFlush(self.d)

    def pixels(self, x, y, w, h):
        image = self.x.XGetImage(self.d, self.root, x, y, w, h, c.c_ulong(-1), 2)
        assert image
        try:
            return c.string_at(image.contents.data, w * h * 4)
        finally:
            self.x.XDestroyImage(image)

    def expect(self, test, what, limit=5):
        end = time.monotonic() + limit
        while not test():
            if self.proc.poll() is not None or time.monotonic() > end:
                raise RuntimeError(f"{what}, cursor {self.cursor()}")
            time.sleep(.003)

    def latency(self, label, combo, test):
        start = time.monotonic()
        self.tap(combo)
        self.expect(test, label + " " + combo)
        ms = (time.monotonic() - start) * 1000
        observations[label].append(ms)
        return ms

    def canvas(self, track):
        # Both earliest cues are visible at 240 samples/pixel. Their cyan
        # top edges have non-overlapping sections on either side of the overlap.
        row = self.pixels(740, 303 if track == NIKA else 513, 157, 1)

        def cyan(offset):
            return sum(b > 145 and g > 145 and r < 110
                       for b, g, r in zip(row[offset::4][:7], row[offset+1::4][:7], row[offset+2::4][:7])) >= 5

        a, b = cyan(0), cyan(600)
        return None if a == b else (NIKA if a else YAN)

    def select(self, track):
        self.click(193, 370 if track == NIKA else 477)

    def open(self, track):
        self.select(track)
        self.tap("Alt_L+End")
        self.expect(lambda: self.pixels(1160, 990, 1, 1)[:3] == b"@@@", "open journal")
        time.sleep(.14)

    def dismiss(self):
        self.click(1762, 1000)
        self.expect(lambda: self.pixels(1160, 990, 1, 1)[:3] != b"@@@", "close journal")

    def commit(self):
        old = qa.SESSION.stat().st_mtime_ns

        def published():
            try:
                return qa.SESSION.stat().st_mtime_ns != old
            except FileNotFoundError:
                return False

        self.latency("save", "Control_L+s", published)
        time.sleep(.07)
        return ET.parse(qa.SESSION)


observations = defaultdict(list)
# Unicode scalar escapes allow exact Cyrillic names on the stock US Xvfb keymap.
patterns = {actor: "^" + "".join(r"\x{%x}" % ord(c) for c in actor) + "$" for actor in qa.ROLES}
keys = {"^": "Shift_L+6", "$": "Shift_L+4", "{": "Shift_L+bracketleft",
        "}": "Shift_L+bracketright", "\\": "backslash", "[": "bracketleft"}


def state(tree):
    assert not qa.armed(tree)
    doc, = tree.findall("Extra/DAWLabSubtitles")
    assert b"".join(base64.b64decode(c.text, validate=True) for c in doc.findall("Chunk")) == qa.ASS
    assert doc.get("lead-ms") == "500" and doc.get("source") == "Быстро.ass"
    assert doc.get("document-id") == document_id
    by_id = {r.attrib["id"]: r.attrib["name"] for r in tree.findall("Routes/Route")}
    filters = {by_id[t.get("id")]: t.get("pattern") for t in doc.findall("Track")}
    assert set(filters) == set(qa.ROLES) and len(doc.findall("Track")) == 2
    assert not qa.regions(tree, "M&E")
    assert sorted((e.get("for"), e.get("other")) for e in tree.findall(".//ExtConnection[@other]")) == [
        (qa.BACKEND, "system:capture_1"), (qa.BACKEND, "system:capture_2")]
    assert not tree.findall("Routes/Route[@name='Master']/IO[@direction='Output']/Port/Connection")
    return doc.attrib["revision"], filters


def history(count, recorded=0):
    root = ET.parse(HISTORY)
    changes = root.findall("UndoTransaction/DAWLabSubtitleCommand")
    # All captures lie inside the last 20 commands. Older settings roll off.
    depth = min(DEPTH, count + recorded)
    assert len(root.findall("UndoTransaction")) == depth, (depth, len(root.getroot()))
    assert len(changes) == depth - recorded, (len(changes), depth, recorded)
    assert not root.findall(".//Chunk")
    assert all(c.get("settings-only") == "1" for c in changes)
    size = HISTORY.stat().st_size
    assert size < 4096 * depth
    print("history", count, "edits", recorded, "takes", depth, "retained", size, "bytes",
          qa.SESSION.stat().st_size, "session")


def exercise(ui):
    ui.launch("gui.log")
    origin = ui.cursor()
    versions = [state(ui.commit())]
    starts = {role: [] for role in qa.ROLES}
    captures = {}
    assert all(ui.canvas(track) == track for track in qa.ROLES)
    roles = {role: role for role in qa.ROLES}

    def enter(pattern):
        ui.click(1240, 594)
        ui.tap("Control_L+a")
        for char in pattern:
            ui.tap(keys.get(char, char))
        time.sleep(.07)

    def edit(track, target):
        assert ui.canvas(track) == roles[track] != target
        ui.open(track)
        enter(patterns[target])
        ms = ui.latency("apply", "Return", lambda: ui.canvas(track) == target)
        ui.dismiss()
        revision, filters = state(ui.commit())
        assert filters == {**versions[-1][1], track: patterns[target]}, filters
        assert revision not in {x[0] for x in versions}
        versions.append((revision, filters))
        roles[track] = target
        print("apply", track, target, round(ms, 1), "ms")
        history(len(versions) - 1, len(captures))

    def undo(track, prior, after):
        for label, key, role, version in (("undo", "Control_L+z", prior, -2),
                                          ("redo", "Control_L+y", after, -1)):
            ui.latency(label, key, lambda: ui.canvas(track) == role)
            assert state(ui.commit()) == versions[version], label

    def navigate(track, stage):
        ui.select(track)
        locate_start()
        first = 150 if roles[track] == NIKA else 200
        for idx, i in enumerate((0, 1, 2, 3, 4, 3, 2, 1, 0)):
            cs = first + i * 100
            key = qa.NEXT if idx <= 4 else qa.PREV
            ui.latency("step-" + stage, key, lambda: ui.cursor() == origin + 2 * cs)
        print("navigate", track, roles[track], stage)

    def record(track):
        nonlocal captures
        cs = 150 if track == NIKA else 200
        locate_start()
        ui.select(track)
        ui.latency("locate-take", qa.NEXT, lambda: ui.cursor() == origin + 2 * cs)
        ui.key("Shift_L+b")
        assert qa.armed(ui.commit()) == [track]
        ui.latency("record-roll", "Shift_L+space", lambda: (ui.cursor() or 0) > origin + 2 * cs)
        ui.expect(lambda: (ui.cursor() or 0) > origin + 2 * (cs + 136), "record")
        starts[track].append(cs)

        def committed():
            try:
                return len(qa.regions(ET.parse(qa.PENDING), track)) == len(starts[track])
            except (FileNotFoundError, ET.ParseError):
                return False

        ui.latency("stop-pending", "space", committed)
        ui.expect(lambda: ui.cursor() == origin + 2 * cs, "Auto Return")
        ui.key("Shift_L+b")
        tree = ui.commit()
        assert state(tree) == versions[-1]
        updated = qa.inspect(tree, starts)
        assert all(updated[sid] == entry for sid, entry in captures.items())
        new, = updated.keys() - captures.keys()
        assert updated[new][4] == str(len(starts[track]) - 1)
        captures = updated
        print("recorded", track, captures[new][:5])
        history(len(versions) - 1, len(captures))
        return new

    def locate_start():
        ui.move(origin + 100, 370)
        ui.key("p")
        ui.move(1450, 770)
        ui.expect(lambda: ui.cursor() == origin + 100, "manual locate")

    for _ in range(4):
        edit(NIKA, YAN)
        undo(NIKA, NIKA, YAN)
        edit(YAN, NIKA)
        navigate(NIKA, "before")
        navigate(YAN, "before")
        edit(NIKA, NIKA)
        edit(YAN, YAN)
        undo(YAN, NIKA, YAN)
    navigate(NIKA, "before")
    for pattern in ("[", patterns[NIKA]):
        ui.open(NIKA)
        enter(pattern)
        ui.key("Return")
        time.sleep(.14)
        ui.dismiss()
        assert state(ui.commit()) == versions[-1]
        history(16)
    print("PASS invalid regex and reapplying current regex leave history unchanged")
    ui.key("7")
    for role in (NIKA, YAN, NIKA, YAN):
        last = record(role)
        navigate(role, "after")
    edit(NIKA, YAN)
    edit(YAN, NIKA)
    navigate(NIKA, "after")
    navigate(YAN, "after")
    edit(NIKA, NIKA)
    edit(YAN, YAN)
    undo(YAN, NIKA, YAN)
    history(20, 4)
    ui.close()

    ui.launch("reopen.log")
    tree = ui.commit()
    assert state(tree) == versions[-1] and qa.inspect(tree, starts) == captures
    for i, role in enumerate((YAN, NIKA, YAN, NIKA), 1):
        target = versions[-1 - i]
        actor = NIKA if target[1][role] == patterns[NIKA] else YAN
        ui.latency("undo-reopened", "Control_L+z", lambda: ui.canvas(role) == actor)
        assert state(ui.commit()) == target
    ui.key("Control_L+z")
    starts[YAN].pop()
    tree = ui.commit()
    assert state(tree) == versions[-5]
    assert qa.inspect(tree, starts) == {sid: value for sid, value in captures.items() if sid != last}
    ui.key("Control_L+y")
    starts[YAN].append(200)
    assert qa.inspect(ui.commit(), starts) == captures
    for i, role in enumerate((NIKA, YAN, NIKA, YAN), 1):
        target = versions[-5 + i]
        actor = NIKA if target[1][role] == patterns[NIKA] else YAN
        ui.latency("redo-reopened", "Control_L+y", lambda: ui.canvas(role) == actor)
        assert state(ui.commit()) == target
    history(20, 4)
    print("PASS history and interleaved takes after reopening")
    ui.open(NIKA)
    for idx, actor in enumerate(qa.ROLES):
        if idx:
            ui.select(actor)  # Keep the journal open when switching roles.
            time.sleep(.25)
        path = qa.SESSION.parent / "Лист записи.csv"
        assert not path.exists()
        ui.click(1568, 681)
        time.sleep(.4)
        ui.key("Return")
        ui.expect(path.is_file, "CSV")
        with path.open(encoding="utf-8-sig", newline="") as stream:
            header, *rows = csv.reader(stream, strict=True)
        assert header[1] == "№ в проекте"
        assert [int(r[1]) for r in rows] == list(range(1 + idx, ROWS + 1, 2))
        assert all(r[5] == actor and int(r[6][:5]) == int(r[1]) for r in rows)
        path.rename(path.with_name(actor + ".csv"))
        print("PASS journal", actor, len(rows), "rows")
    ui.click(1280, 738)
    ui.key("Control_L+End")
    time.sleep(.25)
    ui.key("Return")
    time.sleep(.2)
    ui.dismiss()
    qa.span(ui, 500150, 500225)
    ui.key(qa.PREV)
    qa.span(ui, 500050, 500125)
    ui.key(qa.NEXT)
    qa.span(ui, 500150, 500225)
    ui.close()
    final = ET.parse(qa.SESSION)
    assert state(final) == versions[-1] and qa.inspect(final, starts) == captures
    assert {v[5] for v in captures.values()} == {p.name for p in qa.AUDIO.glob("*.wav")}
    history(20, 4)
    print("PASS last page and navigation: ASS row 10000 -> 9998 -> 10000")


qa.ASS = document()
print("ASS", ROWS, "rows", len(qa.ASS), "bytes")
qa.prepare(False)
document_id = ET.parse(qa.SESSION).find("Extra/DAWLabSubtitles").attrib["document-id"]
ui = Screen()
try:
    exercise(ui)
except BaseException:
    if hasattr(ui, "log") and ui.log.exists():
        print(ui.log.read_text(errors="replace")[-800:])
    raise
finally:
    if hasattr(ui, "proc") and ui.proc.poll() is None:
        ui.proc.terminate()
        ui.proc.wait(timeout=8)
    ui.x.XCloseDisplay(ui.d)
    for label, data in observations.items():
        print(f"{label} n={len(data)} median={statistics.median(data):.1f} max={max(data):.1f} ms")
