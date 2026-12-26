#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Real mixer gestures on a private Xvfb/Dummy demo. Default requires the D3 menu."""
import argparse
import ctypes as c
from dataclasses import dataclass
from pathlib import Path
import subprocess
import tempfile
import time
import xml.etree.ElementTree as ET

SESSION = Path("/test/Studio/Studio.ardour")
URI = "urn:ardour:a-comp"
FIRST, SECOND = 234, 306  # Ян, including both inline displays


def compressors(tree):
    route, = tree.findall("Routes/Route[@name='Ян']")
    return route.findall(f"Processor[@type='lv2'][@unique-id='{URI}']")


def prepare():
    # Deliberately leave make_demo's document untouched. The second insert
    # must come from the mixer's clipboard, not an XML fixture.
    assert len(compressors(ET.parse(SESSION))) == 1, "Demo requires the bundled mono ACE Compressor"


def label(plugin):
    node = plugin.find("Extra/MixerLabel")
    return (node.get("text", ""), node.get("purpose", "")) if node is not None else ("", "")


def control(plugin, symbol):
    node, = plugin.findall(f"Controllable[@symbol='{symbol}']")
    return node.attrib["id"]


def routing(plugin):
    # Compare pin and channel maps including the per-replica nodes.
    def signature(node):
        return node.tag, dict(node.attrib), [signature(child) for child in node]
    return [signature(node) for node in plugin if node.tag.startswith(
        ("Configured", "Custom", "PresetOutput", "InputMap-", "OutputMap-", "ThruMap"))]


def ports(plugin):
    return {p.attrib["symbol"]: float(p.attrib["value"]) for p in plugin.findall("lv2/Port")}


def check(tree, ids, labels, expected_lanes, pins, values):
    plugins = compressors(tree)
    assert len(values) == len(labels) == len(ids)
    assert [p.get("id") for p in plugins] == ids, "Unexpected instance or order"
    assert [label(p) for p in plugins] == labels, [label(p) for p in plugins]
    ctrl_ids = [a.attrib["id"] for p in plugins for a in p.findall("Controllable")]
    assert len(set(ctrl_ids)) == len(ctrl_ids), "Cloned control ID"
    for plugin, expected in zip(plugins, values):
        assert plugin.get("name") == "ACE Compressor" and plugin.get("active") == "1"
        assert routing(plugin) == pins and plugin.get("count") == "1"
        assert ports(plugin) == expected, (ports(plugin), expected)
        lists = plugin.findall("Automation/AutomationList")
        assert len(lists) == 8 and all(a.get("state") == "Off" and len(a) == 0 for a in lists)
    visible = [obj.get("id") for obj in tree.findall("Extra/UI/GUIObjectState/Object")
               if obj.get("visible") == "1" and obj.get("id", "").startswith("automation ")]
    assert sorted(visible) == sorted("automation " + cid for cid in expected_lanes), (visible, expected_lanes)
    return plugins


@dataclass
class Window:
    x: int
    y: int
    w: int
    h: int
    title: str


class Attributes(c.Structure):
    """XWindowAttributes from Xlib.h. Ignore unmapped cached menus."""
    _fields_ = ([(k, c.c_int) for k in ("x", "y", "w", "h", "border", "depth")] +
                [("visual", c.c_void_p), ("root", c.c_ulong), ("options", c.c_int * 4),
                 ("planes", c.c_ulong), ("pixel", c.c_ulong), ("save_under", c.c_int),
                 ("cmap", c.c_ulong), ("installed", c.c_int), ("map_state", c.c_int),
                 ("masks", c.c_long * 3), ("override", c.c_int), ("screen", c.c_void_p)])


class Mixer:
    def __init__(self, proc, x, xt, display, key, legacy):
        self.proc, self.x, self.xt, self.d, self.key = proc, x, xt, display, key
        self.root = x.XDefaultRootWindow(display)
        self.title_atom = x.XInternAtom(display, b"_NET_WM_NAME", 0)
        self.legacy = legacy
        self.extra = 0 if legacy else 20  # D3 prepends the automation submenu
        self.saves = 0

    def windows(self):
        x, d = self.x, self.d
        parent, root, children, count = c.c_ulong(), c.c_ulong(), c.POINTER(c.c_ulong)(), c.c_uint()
        assert x.XQueryTree(d, self.root, c.byref(root), c.byref(parent), c.byref(children), c.byref(count))
        result = []
        try:
            for i in range(count.value):
                win, a = children[i], Attributes()
                if not x.XGetWindowAttributes(d, win, c.byref(a)) or a.map_state != 2 or a.w < 50:
                    continue
                fmt, kind, n, left, data = c.c_int(), c.c_ulong(), c.c_ulong(), c.c_ulong(), c.c_void_p()
                x.XGetWindowProperty(d, win, self.title_atom, 0, 512, 0, 0, c.byref(kind),
                                     c.byref(fmt), c.byref(n), c.byref(left), c.byref(data))
                title = ""
                if data.value:
                    title = c.string_at(data, n.value).decode("utf-8", "replace")
                    x.XFree(data)
                result.append(Window(a.x, a.y, a.w, a.h, title))
        finally:
            if children:
                x.XFree(children)
        return result

    def wait(self, predicate, message, timeout=4):
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            assert self.proc.poll() is None, f"GUI exited during {message}"
            result = predicate()
            if result:
                return result
            time.sleep(.06)
        raise TimeoutError(f"{message}: {self.windows()}")

    def window(self, match, name):
        return self.wait(lambda: next((w for w in self.windows() if match(w)), None), name)

    def pixels(self, x, y, w, h):
        image = self.x.XGetImage(self.d, self.root, x, y, w, h, c.c_ulong(-1), 2)
        assert image
        try:
            return c.string_at(image.contents.data, w * h * 4)
        finally:
            self.x.XDestroyImage(image)

    def move(self, px, py):
        self.xt.XTestFakeMotionEvent(self.d, -1, px, py, 0)
        self.x.XFlush(self.d)
        time.sleep(.08)

    def button(self, down, number=1):
        self.xt.XTestFakeButtonEvent(self.d, number, down, 0)
        self.x.XFlush(self.d)
        time.sleep(.06)

    def click(self, px, py, number=1):
        self.move(px, py)
        self.button(1, number)
        self.button(0, number)

    def mixer(self):
        self.click(1888, 78)
        self.move(800, 555)
        time.sleep(.32)

    def popup(self, y, multiple=False):
        self.click(455, y, 3)
        menu = self.window(lambda w: abs(w.x - 455) < 6 and w.h > 540, "processor popup")
        # Linux builds can append «Хост этого плагина…» for a single insert.
        height = 628 + (0 if multiple else self.extra)
        expected = {height} if multiple or self.legacy else {height, height + 20}
        assert menu.h in expected, f"Wrong build or layout, legacy={self.legacy}, {menu}"
        return menu

    def copy(self):
        for offset in (412, 432):
            menu = self.popup(FIRST)
            self.click(menu.x + 70, menu.y + offset + self.extra)
            time.sleep(.26)

    def edit(self, y, name, purpose="", cancel=False, pair=None):
        if pair:
            # After clearing SECOND it is selected. Ctrl-click adds FIRST.
            assert not self.legacy and y == SECOND
            code = self.x.XKeysymToKeycode(self.d, self.x.XStringToKeysym(b"Control_L"))
            self.xt.XTestFakeKeyEvent(self.d, code, 1, 0)
            try:
                self.click(455, FIRST)
            finally:
                self.xt.XTestFakeKeyEvent(self.d, code, 0, 0)
                self.x.XFlush(self.d)
        menu = self.popup(y, multiple=bool(pair))
        self.click(menu.x + 96, menu.y + 112 + (0 if pair else self.extra))
        dialog = self.window(lambda w: "Подпись в микшере" in w.title or "Подписи в микшере" in w.title,
                             "label dialog")
        assert ("Подпись в микшере" in dialog.title) == self.legacy
        if not self.legacy:
            assert "Ян" in dialog.title, dialog
        fields = [name] if self.legacy else [name, purpose]
        if pair:
            fields.extend(pair)
        for index, field in enumerate(fields):
            if index:
                self.key("Tab")
            self.key("Control_L+a")
            for letter in field or ["BackSpace"]:
                self.key(letter)
        self.key("Escape" if cancel else "Return")
        self.wait(lambda: dialog not in self.windows(), "close label dialog")

    def pinout(self):
        menu = self.popup(SECOND)
        self.click(menu.x + 96, menu.y + 140 + self.extra)
        win = self.window(lambda w: "Порты плагина" in w.title and "ACE Compressor" in w.title, "pinout")
        time.sleep(.24)
        assert win.w >= 600 and win.h >= 200
        # The central drawing contains green input/output pins and their wires.
        canvas = self.pixels(win.x + 180, win.y + 35, 285, win.h - 68)
        green = sum(g > 80 and g > r + 30 and g > b + 40
                    for b, g, r in zip(canvas[::4], canvas[1::4], canvas[2::4]))
        assert green > 100, f"Pin diagram missing ({green} green pixels)"
        self.key("Control_L+w")
        self.wait(lambda: win not in self.windows(), "close pinout")
        print("PASS  pinout", win.title, green, flush=True)

    def touch(self):
        menu = self.popup(SECOND)
        self.click(menu.x + 96, menu.y + 52 + self.extra)
        win = self.window(lambda w: "Ян" in w.title and "ACE Compressor" in w.title, "generic editor")
        if not self.legacy:
            assert "2 ·" in win.title and "voice" in win.title and "quiet" in win.title, win
        time.sleep(.32)
        # Threshold row, a drag rather than an absolute value or XML edit.
        self.move(win.x + 362, win.y + 182)
        self.button(1)
        self.move(win.x + 338, win.y + 182)
        self.move(win.x + 322, win.y + 182)
        self.button(0)
        time.sleep(.2)
        if self.legacy:
            self.click(win.x + 446, win.y + 182)
            modes = self.window(lambda w: w.h == 124 and w.w > 220, "generic automation modes")
            self.click(modes.x + 75, modes.y + modes.h - 12)
            time.sleep(.32)
            # Pinning raises the editor above the plugin on bare Xvfb.
            return
        self.key("Control_L+w")
        self.wait(lambda: win not in self.windows(), "close generic editor")

    def automation(self, y, action):
        assert not self.legacy
        menu = self.popup(y)
        self.move(menu.x + 70, menu.y + 12)
        sub = self.window(lambda w: abs(w.x - menu.x - menu.w) < 10 and 180 <= w.h < 350,
                          "automation submenu")
        # ACE has 8 input parameters. The header occupies one row.
        # Last touch adds a command and separator. A visible lane adds Hide.
        if action == "attack":
            assert sub.h == 184, sub
            offset = 32
        elif action == "pin":
            assert 204 < sub.h < 224, sub
            offset = 12
        else:
            assert action == "hide" and 224 < sub.h < 245, sub
            offset = 32
        self.move(menu.x + menu.w - 8, menu.y + 12)
        self.click(sub.x + 55, sub.y + offset)
        time.sleep(.35)

    def save(self):
        self.move(1100, 515)
        old = SESSION.stat().st_mtime_ns
        self.key("Control_L+s")
        def published():
            try:
                return SESSION.stat().st_mtime_ns != old
            except FileNotFoundError:
                return False

        self.wait(published, "Ctrl+S")
        self.saves += 1
        return ET.parse(SESSION)

    def close(self):
        self.key("Control_L+q")
        assert self.proc.wait(timeout=14) == 0

    def reopen(self):
        self.close()
        with open("reopen.log", "wb") as log:
            self.proc = subprocess.Popen(self.proc.args, stdout=log, stderr=log)
        self.wait(lambda: any(w.w == 1920 and "Studio" in w.title for w in self.windows()),
                  "reopen Studio", 20)
        time.sleep(.8)


def exercise(proc, x, xt, d, key):
    legacy = Path("/test/legacy").exists()
    ui = Mixer(proc, x, xt, d, key, legacy)
    original, = compressors(ET.parse(SESSION))
    pins, sound = routing(original), ports(original)
    assert pins and sound["thr"] == 0
    assert any(item[0] == "InputMap-0" for item in pins) and any(item[0] == "OutputMap-0" for item in pins)
    blank = ("", "")
    one = ("peak", "" if legacy else "loud")
    two = ("voice", "" if legacy else "quiet")
    ui.mixer()
    ui.edit(FIRST, *one)
    initial = ui.save()
    check(initial, [original.get("id")], [one], [], pins, [sound])
    ui.copy()
    tree = ui.save()
    ids = [p.get("id") for p in compressors(tree)]
    assert len(ids) == len(set(ids)) == 2 and ids[1] == original.get("id"), ids
    plugins = check(tree, ids, [one, one], [], pins, [sound, sound])
    threshold, attack = control(plugins[1], "thr"), control(plugins[0], "att")
    print("PASS  copy", ids, "Threshold", threshold, "Attack", attack, flush=True)

    def text_pixels():
        # Binary foreground mask inside the slot, excluding selection borders and LED.
        return bytes(g > 150 for g in ui.pixels(424, SECOND - 7, 81, 14)[1::4])

    before = text_pixels()
    ui.edit(SECOND, *two, cancel=True)
    check(ui.save(), ids, [one, one], [], pins, [sound, sound])
    ui.edit(SECOND, *two)
    check(ui.save(), ids, [one, two], [], pins, [sound, sound])
    after = text_pixels()
    assert sum(a != b for a, b in zip(before, after)) > 20, "Label did not repaint"
    print("PASS  create, copy, cancel, edit and repaint", flush=True)
    ui.pinout()
    check(ui.save(), ids, [one, two], [], pins, [sound, sound])
    ui.touch()
    if not legacy:
        ui.automation(SECOND, "pin")
    tree = ui.save()
    second = ports(compressors(tree)[1])
    assert -30 < second["thr"] < -1, second
    values = [sound, dict(sound, thr=second["thr"])]
    lanes = [threshold]
    check(tree, ids, [one, two], lanes, pins, values)
    print("PASS  Threshold", second["thr"], "pinned via",
          "generic UI (legacy)" if legacy else "mixer last touch", flush=True)
    if not legacy:
        ui.mixer()
        ui.automation(FIRST, "attack")
        lanes.append(attack)
        check(ui.save(), ids, [one, two], lanes, pins, values)
        ui.mixer()
        ui.automation(SECOND, "hide")
        check(ui.save(), ids, [one, two], [attack], pins, values)
        ui.automation(SECOND, "pin")
        check(ui.save(), ids, [one, two], lanes, pins, values)
        print("PASS  independent mixer lanes, hide and re-pin", flush=True)

    def lane_pixels():
        # A newly created lane appends to children. On reopen the processor
        # order can change the order of the rows without changing either ID.
        return sorted(bytes(g > 150 for g in ui.pixels(184, 598 + i * 66, 82, 30)[1::4])
                      for i in range(len(lanes)))

    lane = lane_pixels()
    assert all(sum(mask) > 40 for mask in lane), "No visible automation header in editor"
    assert len(set(lane)) == len(lanes), "Indistinguishable lane headers"
    try:
        ui.reopen()
        assert lane_pixels() == lane, "Reopened automation header differs"
        ui.mixer()
        assert text_pixels() == after, "Reopened mixer label differs"
        restored = check(ui.save(), ids, [one, two], lanes, pins, values)
        assert control(restored[1], "thr") == threshold and control(restored[0], "att") == attack
        ui.edit(SECOND, *blank)
        check(ui.save(), ids, [one, blank], lanes, pins, values)
        assert text_pixels() != after, "Cleared label still displayed"
        final = [one, blank]
        if not legacy:
            # Both rows are committed by one Return, preserving the pinned control IDs.
            final = [("one", "peaks"), ("two", "breath")]
            ui.edit(SECOND, *final[0], pair=final[1])
            check(ui.save(), ids, final, lanes, pins, values)
            print("PASS  Ctrl-click batch, two names and two roles", flush=True)
        ui.close()
        check(ET.parse(SESSION), ids, final, lanes, pins, values)
        print("PASS  reopen, unchanged IDs, remove label, clean exit,", ui.saves, "GUI saves", flush=True)
    except BaseException:
        if ui.proc.poll() is None:
            subprocess.run(["magick", "import", "-window", "root", "reopen-failure.png"], check=False)
        raise
    finally:
        if ui.proc.poll() is None:
            ui.proc.terminate()
            ui.proc.wait(timeout=8)


if __name__ == "__main__":
    from test_gui import run_isolated

    root = Path(__file__).resolve().parents[2]
    default = root / "local/Studio" if (root / "local/Studio/start.sh").exists() else root.parent / "Studio"
    parser = argparse.ArgumentParser(description=__doc__)
    if not __debug__:
        parser.error("Assertions are required, run without python -O")
    parser.add_argument("--legacy", action="store_true", help="Pre-D3 mixer, pin via the generic UI")
    parser.add_argument("--keep", type=Path, help="New directory for an isolated project and logs")
    parser.add_argument("studio", type=Path, default=default, nargs="?")
    args = parser.parse_args()

    def run(folder):
        if args.legacy:
            (folder / "legacy").touch()
        run_isolated(args.studio.resolve(), folder, Path(__file__).resolve(), timeout=100)

    if args.keep:
        args.keep.mkdir(mode=0o700)
        run(args.keep.resolve())
    else:
        with tempfile.TemporaryDirectory(prefix="inserts-gui-") as directory:
            run(Path(directory))
