#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Plugin launch preferences in a disposable Xvfb/Dummy project. Never select an EXE."""
import argparse
import base64
import configparser
from pathlib import Path
import runpy
import shutil
import tempfile


POLICY = Path("/test/home/.config/dawlab9/plugin-hosts.ini")
DIALOG = "Запуск плагинов"


def prepare():
    assert not POLICY.exists()
    # Share the real mixer's X11 helpers and ACE Compressor geometry. Only
    # the test source and our generated fixture are copied into /test.
    global mixer
    mixer = runpy.run_path("/test/test_gui_inserts.py")
    mixer["prepare"]()


def exercise(proc, x, xt, d, key):
    ui = mixer["Mixer"](proc, x, xt, d, key, legacy=False)
    project = mixer["SESSION"].read_bytes()
    delay = "urn:ardour:a-delay"
    compressor = mixer["URI"]

    def dialog(title):
        return ui.window(lambda w: w.title == title, title)

    def closed(title):
        ui.wait(lambda: all(w.title != title for w in ui.windows()), f"close {title}")

    def window_menu(steps):
        ui.click(325, 12)  # Окна
        ui.window(lambda w: abs(w.x - 308) < 12 and w.h > 400, "Окна")
        key("End")
        for _ in range(steps):
            key("Up")
        key("Return")

    def global_hosts():
        window_menu(10)
        return dialog(DIALOG)

    def plugin_hosts():
        ui.popup(mixer["FIRST"])
        key("End")
        key("Return")
        return dialog(DIALOG)

    def save(default="InProcess", override=None):
        previous = POLICY.read_bytes() if POLICY.exists() else None
        key("Control_L+Return")
        closed(DIALOG)
        raw = POLICY.read_bytes()
        assert raw != previous, "Ctrl+Enter did not save a new generation"
        policy = configparser.ConfigParser(interpolation=None)
        policy.read_string(raw.decode())
        expected = {"Policy", "Defaults"}
        if override:
            uri, host = override
            group = "Plugin LV2 " + base64.b64encode(uri.encode()).decode()
            expected.add(group)
            assert dict(policy[group]) == {"host": host}, raw
        assert set(policy.sections()) == expected, raw
        assert dict(policy["Defaults"]) == dict(host=default, wine="", prefix="",
                                                dxvk="false", vkd3d="false"), raw

    def set_native(win, action):
        ui.click(win.x + win.w - 69, win.y + 151)  # «Из общих» for the native host
        ui.click(win.x + 185, win.y + 151)
        key(action)
        key("Return")

    def search(name):
        ui.click(m.x + 65, m.y + 42)
        key("Control_L+a")
        for letter in (["a", "minus", *name] if name else ["BackSpace"]):
            key(letter)

    def choose_delay():
        search("delay")
        ui.click(m.x + 490, m.y + 73)

    def hint():
        return ui.pixels(m.x + 360, m.y + 14, 150, 16)

    def unavailable():
        ui.click(m.x + 272, m.y + 22)
        ui.move(m.x + 65, m.y + 40)
        assert not any(w.title == DIALOG for w in ui.windows()), "No valid manager selection"

    window_menu(11)
    m = dialog("Управление плагинами")
    assert delay.encode() not in project
    unavailable()
    empty = hint()
    choose_delay()
    ui.wait(lambda: hint() != empty, "selected plugin key")
    selected = hint()
    search("")  # Keep the target when restoring and sorting the full list.
    ui.click(m.x + 551, m.y + 49)
    assert hint() == selected, "Manager changed target on sort"
    ui.click(m.x + 272, m.y + 22)
    dialog(DIALOG)
    key("Escape")
    closed(DIALOG)
    assert not POLICY.exists()
    key("space")  # Activate the focused button after cancellation.
    set_native(dialog(DIALOG), "Down")
    save("Auto", (delay, "InProcess"))
    search("comp")  # Filter out the chosen ID while keeping other rows.
    ui.wait(lambda: hint() == empty, "cleared manager target")
    unavailable()
    key("Control_L+w")
    closed(m.title)
    window_menu(11)
    m = dialog(m.title)
    choose_delay()
    ui.click(m.x + 272, m.y + 22)
    dialog(DIALOG)
    save("Auto", (delay, "InProcess"))
    ui.click(m.x + 272, m.y + 22)
    win = dialog(DIALOG)
    ui.click(win.x + win.w - 69, win.y + 151)
    save(default="Auto")
    key("Control_L+w")
    closed(m.title)
    print("PASS  manager selection, cancellation, sort, filter, reopen, restore inheritance", flush=True)

    global_hosts()
    key("Down")  # Auto -> InProcess
    save()
    global_hosts()
    before = POLICY.read_bytes()
    key("Alt_L+r")
    timing = dialog("Звук и работа в реальном времени")
    key("Escape")
    closed(timing.title)
    key("Alt_L+s")
    scan = dialog("Профиль Windows VST")
    key("space")  # preview only, in the empty test profile
    key("Escape")
    closed(scan.title)
    assert POLICY.read_bytes() == before
    print("PASS  RT inspector, Windows preview and immediate close", flush=True)
    key("Alt_L+e")  # Установить из EXE…
    form = dialog("Установка плагина Windows")
    ui.click(form.x + form.w - 32, form.y + 42)
    chooser = dialog("Выберите установщик Windows")
    key("Escape")
    closed(chooser.title)
    key("Escape")
    closed(form.title)
    assert POLICY.read_bytes() == before
    save()
    print("PASS  global host saved and reloaded, EXE chooser and installation cancelled", flush=True)

    ui.mixer()
    win = plugin_hosts()
    # GTK2 can reserve three lines and still paint only the first one.
    # Probe the middle and final lines of both notes in the private display.
    def notes_visible():
        return all(sum(v > 150 for v in ui.pixels(win.x + 4, win.y + y - 6, 180, 12)[1::4]) > 50
                   for y in (104, 120, 320, 336))

    ui.wait(notes_visible, "multiline host notes")
    set_native(win, "Home")
    save(override=(compressor, "Auto"))
    plugin_hosts()
    save(override=(compressor, "Auto"))
    global_hosts()
    save(override=(compressor, "Auto"))
    key("Control_L+q")
    assert proc.wait(timeout=12) == 0
    assert mixer["SESSION"].read_bytes() == project, "Host policy changed the project"
    assert "CRITICAL" not in Path("gui.log").read_text(errors="replace")
    print("PASS  last processor action, LV2 override round trip, unchanged project")


if __name__ == "__main__":
    from test_gui import run_isolated

    here = Path(__file__).resolve()
    root = here.parents[2]
    default = root / "local/Studio" if (root / "local/Studio/start.sh").exists() else root.parent / "Studio"
    parser = argparse.ArgumentParser(description=__doc__)
    if not __debug__:
        parser.error("Assertions are required, run without python -O")
    parser.add_argument("--keep", type=Path, help="New directory for an isolated project and logs")
    parser.add_argument("studio", type=Path, default=default, nargs="?")
    args = parser.parse_args()

    def run(folder):
        helper = here.with_name("test_gui_inserts.py")
        shutil.copyfile(helper, folder / helper.name)
        run_isolated(args.studio.resolve(), folder, here)

    if args.keep:
        args.keep.mkdir(mode=0o700)
        run(args.keep.resolve())
    else:
        with tempfile.TemporaryDirectory() as folder:
            run(Path(folder))
