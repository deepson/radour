#!/usr/bin/python3 -I
# SPDX-License-Identifier: GPL-3.0-or-later
"""Exercise installer or paired VST2 controls in an isolated editor with inert handlers."""
import argparse
import base64
import configparser
import json
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import sys
import tempfile
import time


ROOT = Path("/studio")
LIB = ROOT / "lib/ardour9"
HELPER = LIB / "dawlab-installer"
SCANNER = LIB / "dawlab-scan-windows"
COMPAT = LIB / "dawlab-compat-check"
PAIR = LIB / "dawlab-pair-windows"
PAIR_TEST = Path("/test/paired")
NAMED_TEST = Path("/test/named")
AFTER = Path("/test/after-install")
FAIL = Path("/test/fail-installer")
WAIT = Path("/test/install-running")
OFFER = "Поиск VST после установки"
PROFILE = "Профиль Windows VST"
HOME = Path("/test/home")
DATA = Path("/test/Данные Windows")
CONFIG = HOME / ".config/dawlab9/config"
POLICY = CONFIG.with_name("plugin-hosts.ini")
SESSION = Path("/test/Studio/Studio.ardour")
SETUP = Path("/test/Вход/Установка звука 'А' $HOME & (1).ExE")
SAVED = Path("/test/Среды/Общая версия/wine")
CUSTOM = Path("/test/Среды/Разовый выбор/wine")
CUSTOM_PFX = HOME / "Разовый выбор"
PLUGIN = Path("/test/Среды/Плагин delay/proton")
PLUGIN_PFX = Path("/test/Префиксы/Задержка/pfx")
DEFAULT_PFX = DATA / "dawlab9/windows/default/pfx"
URI = "urn:ardour:a-delay"
GROUP = "Plugin LV2 " + base64.b64encode(URI.encode()).decode()
FORM = "Установка плагина Windows"
CONFIRM = "Запустить установщик Windows?"
CHOOSERS = ("Выберите установщик Windows", "Выберите исполняемый файл Wine / Proton",
            "Выберите папку префикса")
DISABLED = ("dawlab-launch-windows", "dawlab-windows-vst", "dawlab-remember-windows")
CALLS = Path("/test/calls")
INERT = b"DAW Lab fixture only, no Windows code\n"
STARTUP_POLLS = 180


def fake(args):
    # No exec, shell or subprocess. Log unexpected calls too, including
    # duplicate launches and calls made without explicit confirmation.
    assert Path("/test/isolated").is_file() and os.getenv("HOME") == str(HOME)
    assert not Path("/dev/snd").exists() and not (ROOT / "runtime").exists()
    record = dict(argv=args, data=os.getenv("DAWLAB_WINDOWS_DATA_HOME"),
                  xdg=os.getenv("XDG_DATA_HOME"), wineprefix=os.getenv("WINEPREFIX"),
                  unchanged=SETUP.read_bytes() == INERT)
    target = CALLS / f"{time.monotonic_ns():020d}-{os.getpid()}.tmp"
    target.write_text(json.dumps(record))
    target.rename(target.with_suffix(".json"))
    if Path(__file__) == COMPAT:
        assert NAMED_TEST.exists() and not os.getenv("DISPLAY")
        assert args[::2] == ["--wine", "--prefix", "--prepare-named"]
        print(json.dumps(dict(schema=1, dry_run=True, ok=True, ready=False, code="prepare_named",
                              message="Проверено без создания", loader=args[1], prefix=args[3],
                              vst=dict(ok=True, message="Мост доступен"))))
    elif Path(__file__) == PAIR:
        assert PAIR_TEST.exists()
        assert args[:2] == ["--wine", str(SAVED)] and args[2:6:2] == ["--prefix", "--prefix"]
        if args[6:]:
            assert args[6:] == ["--launch", "--confirm-sha256", "d" * 64]
            assert os.getenv("DISPLAY")
            return 0
        assert not os.getenv("DISPLAY")
        if FAIL.exists():
            print(json.dumps(dict(ok=False, error="Нужен свежий кэш VST2")))
            return 1
        profiles = [dict(prefix=p, revision=str(i) * 64,
                         modules=[dict(dll=p + "/drive_c/VST/Голос " + str(i) + ".dll", ids=[i, 100+i])])
                    for i, p in enumerate(args[3:6:2], 1)]
        print(json.dumps(dict(schema=1, mode="paired-vst2", ok=True, dry_run=True, root=str(ROOT),
                              profiles=profiles, sha256="d"*64, runtime=dict(WINELOADER=str(SAVED)))))
    elif Path(__file__) == SCANNER:
        assert AFTER.exists() and len(args) == 4 and args[::2] == ["--prefix", "--wine"]
        print(json.dumps(dict(schema=1, ok=True, activated=False, dry_run=True, root=str(ROOT),
                              prefix=args[1], wine=args[3], candidates=0, plugins=0,
                              scan={}, sources=dict(vst2=[], vst3=[]))))
    elif FAIL.exists():
        return 17
    elif WAIT.exists():
        deadline = time.monotonic() + 8
        while WAIT.exists():
            assert time.monotonic() < deadline, "preferences blocked while installer is running"
            time.sleep(.025)
    return 0


def prepare():
    if (__file__ != "/scenario.py" or Path.cwd() != Path("/test") or os.getenv("HOME") != str(HOME)
            or not Path("/test/isolated").is_file() or not os.getenv("DISPLAY", "").startswith(":")):
        raise RuntimeError("Only the private Xvfb/Dummy namespace may prepare this fixture")
    assert not Path("/dev/snd").exists()
    assert [f.name for f in (LIB / "backends").iterdir()] == ["libdummy_audiobackend.so"]
    assert HELPER.read_bytes() == Path(__file__).read_bytes()
    if PAIR_TEST.exists():
        assert PAIR.read_bytes() == HELPER.read_bytes()
    if AFTER.exists():
        assert SCANNER.read_bytes() == HELPER.read_bytes()
    else:
        assert not SCANNER.stat().st_mode & 0o111
    assert not any((LIB / name).stat().st_mode & 0o111 for name in DISABLED)
    assert not (ROOT / "runtime").exists() and not CONFIG.exists()
    # Use only the bundled CLI and Dummy in this mount namespace.
    seed = Path("/test/seed")
    seed.mkdir()
    env = dict(LV2_PATH=str(LIB / "LV2"), HOME=str(seed), LANG="C", PATH="/usr/bin:/bin", LD_LIBRARY_PATH=str(LIB),
               ARDOUR_DLL_PATH=str(LIB), ARDOUR_DATA_PATH=str(ROOT / "share/ardour9"),
               ARDOUR_CONFIG_PATH=str(ROOT / "etc/ardour9"), ARDOUR_BACKEND_PATH=str(LIB / "backends"))
    with open("seed.log", "wb") as log:
        subprocess.run([LIB / "utils/dawlab9-new_session", "-m", "2", "-s", "48000", SESSION.parent],
                       cwd=seed, env=env, stdout=log, stderr=log, check=True, timeout=30)
    assert SESSION.is_file()
    state = '<instant><no-memory-warning/><Main x="0" y="0" w="1920" h="1080" current-tab="editor"/></instant>'
    SESSION.with_name("instant.xml").write_text(state.replace("</instant>", '<Editor zoom="105" left-frame="0" playhead="0"/></instant>'))
    CONFIG.parent.mkdir(parents=True)
    for name in (".a9", ".nevernag"):
        CONFIG.with_name(name).touch()
    CONFIG.with_name("instant.xml").write_text(state)
    CONFIG.write_text("""<Ardour>
<Config><Option name="hide-dummy-backend" value="0"/></Config>
<Extra><AudioMIDISetup><EngineStates>
<State backend="None (Dummy)" driver="Normal Speed" device="Silence" input-device="" output-device="" sample-rate="48000" buffer-size="1024" n-periods="0" input-latency="0" output-latency="0" lm-input="" lm-output="" active="1" use-buffered-io="0" midi-option="1 in, 1 out, Silence" lru="1"><MIDIDevices/></State>
</EngineStates></AudioMIDISetup></Extra></Ardour>""")
    CALLS.mkdir()
    for path in (SAVED, CUSTOM, PLUGIN, SETUP):
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(INERT)
        # Picker checks X_OK for a runtime. These are plain text fixtures
        # without an interpreter or binary headers. The EXE has no X bit.
        path.chmod(0o600 if path == SETUP else 0o700)
    for folder in (CUSTOM_PFX, PLUGIN_PFX):
        folder.mkdir(parents=True)
    POLICY.write_text("[Policy]\nversion=1\ngeneration=00acb062-c023-438e-834a-e791c5769222\n"
                      f"[Defaults]\nhost=Auto\nwine={SAVED}\nprefix=\ndxvk=false\nvkd3d=false\n"
                      f"[{GROUP}]\nwine={PLUGIN}\nprefix={PLUGIN_PFX}\ndxvk=false\n")


def exercise(proc, x, xt, d, key):
    # Tk owns only a hidden clipboard on the private X server. Ctrl+V
    # exercises the real GtkFileChooser location field, including UTF-8.
    import tkinter
    hosts = runpy.run_path("/test/test_gui_hosts.py")
    mixer = runpy.run_path("/test/test_gui_inserts.py")
    ui = mixer["Mixer"](proc, x, xt, d, key, legacy=False)
    clip = tkinter.Tk()
    clip.withdraw()
    clip.update()
    assert POLICY == hosts["POLICY"]
    original = POLICY.read_bytes()
    project = SESSION.read_bytes()
    expected = []

    def snapshot(name):
        if Path("evidence").exists() and shutil.which("magick"):
            subprocess.run(["magick", "import", "-window", "root", name + ".png"], timeout=8, check=True)

    def dialog(title):
        return ui.window(lambda w: w.title == title, title)

    def closed(title):
        ui.wait(lambda: all(w.title != title for w in ui.windows()), f"close {title}")

    def menu(steps):
        ui.click(325, 12)
        ui.window(lambda w: abs(w.x - 308) < 12 and w.h > 400, "Окна")
        key("End")
        for _ in range(steps):
            key("Up")
        key("Return")

    def calls():
        return [json.loads(p.read_bytes()) for p in sorted(CALLS.glob("*.json"))]

    def unchanged():
        actual = calls()
        assert actual == expected, (actual, expected)
        assert POLICY.read_bytes() == original

    def open_form():
        key("Alt_L+e")
        form = dialog(FORM)
        ui.move(form.x + 10, form.y + 10)
        unchanged()
        return form

    def paste(value):
        clip.clipboard_clear()
        clip.clipboard_append(str(value))
        clip.update()
        key("Control_L+v")
        limit = time.monotonic() + .3
        while time.monotonic() < limit:
            clip.update()
            time.sleep(.01)

    def choose(form, row, path):
        ui.click(form.x + form.w - 32, form.y + 42 + row * 32)
        chooser = dialog(CHOOSERS[row])
        if row == 2:
            # SELECT_FOLDER has no location entry in Recent Documents.
            assert path == CUSTOM_PFX
            assert [p for p in HOME.iterdir() if not p.name.startswith(".")] == [path]
            key("Alt_L+Home")
            ui.move(chooser.x + 185, chooser.y + 105)
            snapshot("folder")
            ui.click(chooser.x + 220, chooser.y + 125)
            ui.click(chooser.x + chooser.w - 52, chooser.y + chooser.h - 23)
        else:
            key("Control_L+l")
            key("Control_L+a")
            paste(path)
            key("Return")
        closed(CHOOSERS[row])
        unchanged()

    def summary(form):
        ui.click(form.x + form.w - 75, form.y + form.h - 20)
        win = dialog(CONFIRM)
        ui.move(win.x + 10, win.y + 10)
        unchanged()
        return win

    def details(win, wine, prefix=None, dxvk=False, named=False):
        # Read the actual confirmation TextView before allowing a launch.
        clip.clipboard_clear()
        clip.update()
        ui.click(win.x + 70, win.y + 110)
        key("Control_L+a")
        clip.update()
        text = clip.selection_get(selection="PRIMARY", type="UTF8_STRING")
        assert str(SETUP) in text.splitlines(), text
        runtime = str(wine) if wine else "Комплектный Wine — /studio/runtime/wine/bin/wine"
        folder = str(prefix) if prefix else f"Префикс DAW Lab — {DEFAULT_PFX}"
        assert runtime in text.splitlines() and folder in text.splitlines(), text
        assert ("DXVK" in text) == dxvk and "VKD3D" not in text, text
        assert ("подготовлен заранее" in text) == (bool(prefix) and not named), text
        assert ("Создать новый префикс" in text) == named, text
        unchanged()

    def accept(win):
        ui.click(win.x + win.w - 70, win.y + win.h - 20)
        closed(CONFIRM)
        closed(FORM)

    def launch(win, *extra, action="later"):
        unchanged()
        if action == "fail":
            FAIL.touch()
        if action == "background" and AFTER.exists():
            WAIT.touch()
        accept(win)
        expected.append(dict(argv=["--exe", str(SETUP), *map(str, extra)], data=str(DATA),
                             xdg=str(DATA), wineprefix=None, unchanged=True))
        ui.wait(lambda: len(calls()) >= len(expected), "fake installer JSON", 6)
        unchanged()
        if action == "background" and AFTER.exists():
            assert all(w.title != OFFER for w in ui.windows())
            return
        if action == "fail":
            alert = ui.window(lambda w: not w.title and 200 < w.w < 1100 and 80 < w.h < 300,
                              "installer error")
            ui.click(alert.x + alert.w - 55, alert.y + alert.h - 23)
            ui.wait(lambda: alert not in ui.windows(), "dismiss installer failure")
            FAIL.unlink()
            assert all(w.title != OFFER for w in ui.windows())
            unchanged()
            return
        if AFTER.exists():
            offer = dialog(OFFER)
        else:
            # Earlier boxes have no post-install question.
            try:
                offer = ui.wait(lambda: next((w for w in ui.windows() if w.title == OFFER), None),
                                "optional installer offer", .6)
            except TimeoutError:
                return
        unchanged()
        if action == "later" or not AFTER.exists():
            ui.click(offer.x + offer.w - 195, offer.y + offer.h - 22)
            closed(OFFER)
            unchanged()
            return
        snapshot("offer")
        ui.click(offer.x + offer.w - 65, offer.y + offer.h - 22)
        scan = dialog(PROFILE)
        closed(OFFER)
        wine = extra[extra.index("--wine") + 1] if "--wine" in extra else ROOT / "runtime/wine/bin/wine"
        prefix = extra[extra.index("--prefix") + 1] if "--prefix" in extra else DEFAULT_PFX
        # With the plugin manager also open Xvfb may retain its keyboard
        # focus. Select the path rows in this TextView with the pointer.
        ui.move(scan.x + 11, scan.y + 94)
        ui.button(1)
        ui.move(scan.x + 40, scan.y + 115)
        ui.move(scan.x + 500, scan.y + 197)
        ui.button(0)
        clip.update()
        lines = clip.selection_get(selection="PRIMARY", type="UTF8_STRING").splitlines()
        assert str(wine) in lines and str(prefix) in lines, lines
        unchanged()  # Even opening the scan dialog must not start discovery.
        if action == "preview":
            ui.click(scan.x + 46, scan.y + scan.h - 59)
            expected.append(dict(argv=["--prefix", str(prefix), "--wine", str(wine)], data=None,
                                 xdg=str(DATA), wineprefix=None, unchanged=True))
            ui.wait(lambda: len(calls()) >= len(expected), "scan preview")
            unchanged()
        ui.click(scan.x + scan.w - 52, scan.y + scan.h - 21)
        closed(PROFILE)
        unchanged()

    def selected():
        form = open_form()
        choose(form, 0, SETUP)
        return form

    def named(host):
        title = "Новый префикс Wine"
        name = "Партия_А-٧"
        folder = DATA / "dawlab9/windows/named"
        prefix = folder / name / "pfx"
        extra = ["--wine", str(SAVED), "--prefix", str(prefix), "--prepare-named", name]

        def enter(form, value):
            ui.click(form.x + form.w - 64, form.y + 142)
            win = dialog(title)
            key("Control_L+a")
            paste(value)
            snapshot("new-prefix")
            ui.click(win.x + win.w - 48, win.y + win.h - 22)
            unchanged()

        form = open_form()
        enter(form, "../out")
        dialog(title)
        key("Escape")
        closed(title)
        assert not folder.exists()
        (folder / "Занято").mkdir(parents=True)
        enter(form, "Занято")
        alert = ui.window(lambda w: not w.title and 200 < w.w < 1100 and 80 < w.h < 300,
                          "occupied prefix warning")
        ui.click(alert.x + alert.w - 55, alert.y + alert.h - 23)
        ui.wait(lambda: alert not in ui.windows(), "dismiss occupied prefix warning")
        key("Escape")
        closed(title)
        enter(form, name)
        closed(title)
        assert not prefix.parent.exists()
        # A check before EXE selection must only contact the dry-run helper.
        ui.click(form.x + 80, form.y + form.h - 20)
        check = dialog("Проверка окружения")
        expected.append(dict(argv=extra, data=str(DATA), xdg="/test/bridge-data", wineprefix=None, unchanged=True))
        ui.wait(lambda: len(calls()) >= len(expected), "named dry run")
        unchanged()
        time.sleep(.2)
        ui.click(check.x + 65, check.y + 100)
        key("Control_L+a")
        clip.update()
        text = clip.selection_get(selection="PRIMARY", type="UTF8_STRING")
        assert "Проверено без создания" in text and str(prefix) in text and "DXVK выключен" in text, text
        key("Escape")
        closed(check.title)
        assert not prefix.parent.exists()
        choose(form, 0, SETUP)
        win = summary(form)
        details(win, SAVED, prefix, named=True)
        ui.click(win.x + win.w - 350, win.y + win.h - 20)
        closed(CONFIRM)
        choose(form, 2, CUSTOM_PFX)
        win = summary(form)
        details(win, SAVED, CUSTOM_PFX)
        launch(win, "--wine", SAVED, "--prefix", CUSTOM_PFX)
        form = selected()
        enter(form, name)
        closed(title)
        win = summary(form)
        details(win, SAVED, prefix, named=True)
        launch(win, *extra, action="preview")
        # Named paths do not leak into the next invocation.
        form = selected()
        win = summary(form)
        details(win, SAVED)
        key("Escape")
        closed(CONFIRM)
        closed(FORM)
        key("Escape")
        closed(host.title)
        ui.close()
        unchanged()
        assert len(expected) == 4 and not prefix.parent.exists() and not DEFAULT_PFX.exists()
        assert SESSION.read_bytes() == project and b"CRITICAL" not in Path("gui.log").read_bytes()
        print("PASS  named Wine prefix, invalid and occupied names, dry run, manual reset, preview, no persistence")

    def pair(host):
        ui.click(host.x + 317, host.y + host.h - 59)
        win = dialog("Два префикса Windows VST2")
        snapshot("pair")
        unchanged()
        paste(str(CUSTOM_PFX))  # initial keyboard focus is on prefix 2
        view = win.x + 44, win.y + win.h - 59
        launch = win.x + 175, win.y + win.h - 59
        title = "Разовый запуск Windows VST2"

        def verify(first, execute=False):
            args = ["--wine", str(SAVED), "--prefix", str(first), "--prefix", str(CUSTOM_PFX)]
            if execute:
                args.extend(["--launch", "--confirm-sha256", "d"*64])
            expected.append(dict(argv=args, data=None, xdg=str(DATA), wineprefix=None, unchanged=True))
            ui.wait(lambda: len(calls()) >= len(expected), "paired VST2 handler")
            time.sleep(.18)
            unchanged()

        FAIL.touch()
        ui.click(*view)
        verify(DEFAULT_PFX)
        FAIL.unlink()
        ui.click(*launch)
        assert all(w.title != title for w in ui.windows())
        unchanged()
        ui.click(*view)
        verify(DEFAULT_PFX)
        snapshot("pair-ready")
        ui.click(win.x + 45, win.y + 225)
        key("Control_L+a")
        clip.update()
        details = clip.selection_get(selection="PRIMARY", type="UTF8_STRING")
        for item in (str(DEFAULT_PFX), str(CUSTOM_PFX), "Голос 1.dll", "Голос 2.dll",
                     "VST2 ID  1  101", "VST2 ID  2  102", "d"*64):
            assert item in details, details
        ui.click(*launch)
        dialog(title)
        key("Return")  # cancellation is the default action
        closed(title)
        unchanged()
        ui.click(win.x + 132, win.y + 70)
        key("Control_L+a")
        paste(str(PLUGIN_PFX))
        ui.click(*launch)
        assert all(w.title != title for w in ui.windows())
        unchanged()
        ui.click(*view)
        verify(PLUGIN_PFX)
        ui.click(*launch)
        confirm = dialog(title)
        snapshot("confirm-pair")
        ui.click(confirm.x + confirm.w - 60, confirm.y + confirm.h - 21)
        closed(title)
        verify(PLUGIN_PFX, True)
        ui.click(*launch)  # consumed proof cannot start a second copy
        assert all(w.title != title for w in ui.windows())
        ui.click(win.x + win.w - 52, win.y + win.h - 21)
        closed(win.title)
        key("Escape")
        closed(host.title)
        ui.close()
        unchanged()
        assert SESSION.read_bytes() == project and not DEFAULT_PFX.exists()
        assert b"CRITICAL" not in Path("gui.log").read_bytes()
        print("PASS  two prefixes, stale cache, complete ID list, cancel, edit and one confirmed handoff", flush=True)

    try:
        menu(10)
        host = dialog(hosts["DIALOG"])
        snapshot("host")
        if PAIR_TEST.exists():
            return pair(host)
        if NAMED_TEST.exists():
            return named(host)
        ui.click(host.x + 84, host.y + host.h - 59)  # «Установить из EXE…»
        form = dialog(FORM)
        snapshot("form")
        ui.click(form.x + form.w - 32, form.y + 42)
        dialog(CHOOSERS[0])
        key("Escape")
        closed(CHOOSERS[0])
        ui.click(form.x + form.w - 75, form.y + form.h - 20)
        dialog(FORM)
        assert not any(w.title == CONFIRM for w in ui.windows())
        key("Escape")
        closed(FORM)
        unchanged()
        win = summary(selected())
        # Check all three visible lines of the trust warning on the
        # Russian default theme. The details below use X11 PRIMARY.
        for dy in (10, 26, 42):
            pixels = ui.pixels(win.x + 4, win.y + dy - 6, 175, 12)
            assert sum(v > 150 for v in pixels[1::4]) > 50, f"warning clipped at {dy}"
        snapshot("summary")
        key("Return")  # Default focus must stay on Cancel.
        closed(CONFIRM)
        closed(FORM)
        unchanged()
        print("PASS  chooser, empty form and confirmation cancelled", flush=True)

        # Change only the inert fixture after the last visible check.
        win = summary(selected())
        SETUP.write_bytes(INERT + b"changed")
        accept(win)
        alert = ui.window(lambda w: not w.title and 200 < w.w < 1100 and 80 < w.h < 300,
                          "changed installer warning")
        snapshot("changed")

        def dismiss():
            ui.click(alert.x + alert.w - 55, alert.y + alert.h - 23)
            ui.move(host.x + 10, host.y + 10)

        dismiss()
        try:
            ui.wait(lambda: alert not in ui.windows(), "dismiss while preferences open", 1)
            blocked = False
        except TimeoutError:
            blocked = True
            snapshot("blocked")
            print("WARN  Close ignored while launch preferences are modal", flush=True)
            ui.click(host.x + host.w - 155, host.y + host.h - 20)  # cancel preferences
            closed(host.title)
            if alert in ui.windows():
                dismiss()
            ui.wait(lambda: alert not in ui.windows(), "changed installer warning closed")
            menu(10)
            host = dialog(host.title)
        unchanged()
        SETUP.write_bytes(INERT)
        print("PASS  changed installer rejected after confirmation", flush=True)

        if AFTER.exists():
            launch(summary(selected()), "--wine", SAVED, "--prepare-default", action="fail")
            print("PASS  failed installer offers no scan", flush=True)

        ui.click(host.x + 110, host.y + 194)  # DXVK on, still unsaved
        win = summary(selected())
        details(win, SAVED)
        launch(win, "--wine", SAVED, "--prepare-default", action="background")
        key("Control_L+Return")
        closed(host.title)
        original = POLICY.read_bytes()
        prefs = configparser.ConfigParser(interpolation=None)
        prefs.read_string(original.decode())
        assert prefs["Defaults"].getboolean("dxvk") and prefs["Defaults"]["wine"] == str(SAVED), original
        assert dict(prefs[GROUP]) == dict(wine=str(PLUGIN), prefix=str(PLUGIN_PFX), dxvk="false"), original
        if AFTER.exists():
            # The private helper cannot exit until its originating preferences
            # window is gone. A late success must still offer, never auto-scan.
            WAIT.unlink()
            offer = dialog(OFFER)
            ui.click(offer.x + offer.w - 195, offer.y + offer.h - 22)
            closed(OFFER)
            unchanged()
            print("PASS  preferences closed before installer exit, late offer deferred", flush=True)
        print("PASS  no DXVK until saved, exact Unicode argv and data home", flush=True)

        menu(10)
        dialog(host.title)
        form = selected()
        win = summary(form)
        snapshot("dxvk")
        details(win, SAVED, dxvk=True)
        ui.click(win.x + win.w - 350, win.y + win.h - 20)  # Назад
        closed(CONFIRM)
        dialog(FORM)
        unchanged()
        choose(form, 1, CUSTOM)
        choose(form, 2, CUSTOM_PFX)
        win = summary(form)
        snapshot("custom")
        details(win, CUSTOM, CUSTOM_PFX)
        launch(win, "--wine", CUSTOM, "--prefix", CUSTOM_PFX, action="preview")
        print("PASS  Back, one-time Wine and prefix, DXVK omitted", flush=True)

        form = selected()
        win = summary(form)
        details(win, SAVED, dxvk=True)
        launch(win, "--wine", SAVED, "--prepare-default", "--dxvk", action="close")
        key("Escape")
        closed(host.title)
        print("PASS  saved settings restored, DXVK requested", flush=True)

        menu(11)
        m = dialog("Управление плагинами")
        assert URI.encode() not in project
        ui.click(m.x + 65, m.y + 42)
        key("Control_L+a")
        for letter in ("a", "minus", *"delay"):
            key(letter)
        ui.click(m.x + 490, m.y + 73)
        ui.click(m.x + 272, m.y + 22)
        individual = dialog(host.title)
        snapshot("individual")
        ui.click(individual.x + 90, individual.y + individual.h - 59)
        form = dialog(FORM)
        choose(form, 0, SETUP)
        win = summary(form)
        snapshot("plugin")
        details(win, PLUGIN, PLUGIN_PFX)
        launch(win, "--wine", PLUGIN, "--prefix", PLUGIN_PFX, action="preview")
        form = selected()
        ui.click(form.x + 98, form.y + 142)  # bundled Wine
        ui.click(form.x + 274, form.y + 142)  # DAW Lab prefix
        win = summary(form)
        snapshot("bundled")
        details(win, None)
        launch(win, "--prepare-default", action="preview")
        key("Escape")
        closed(host.title)
        key("Control_L+w")
        closed(m.title)
        ui.close()
        unchanged()
        assert SESSION.read_bytes() == project
        assert not DEFAULT_PFX.exists() and not list(CALLS.glob("*.tmp"))
        assert all(p.read_bytes() == INERT for p in (SETUP, SAVED, CUSTOM, PLUGIN))
        assert b"CRITICAL" not in Path("gui.log").read_bytes()
        print("PASS  ACE Delay override and bundled reset, policy and session intact, clean exit", flush=True)
        if AFTER.exists():
            assert len(expected) == 9
            print("PASS  post-install offer, opt-out and exactly three explicit previews", flush=True)
        if Path("strict").exists():
            assert not blocked, "Cannot close the changed installer warning while preferences are open"
    finally:
        clip.destroy()


def isolated(studio, tools, folder, args):
    # The standard run_isolated binds the entire installation. Use the same
    # /check.py X11 harness but expose just these read-only components, with
    # an inert substitute for every Windows entry point and no runtime.
    here = Path(__file__).resolve()
    (folder / "runtime").mkdir(mode=0o700)
    (folder / "home").mkdir(mode=0o700)
    (folder / "isolated").touch(mode=0o600)
    (folder / "disabled").touch(mode=0o600)
    if args.strict:
        (folder / "strict").touch()
    if args.after_install:
        (folder / AFTER.name).touch()
    if args.pair:
        (folder / PAIR_TEST.name).touch()
    if args.named:
        (folder / NAMED_TEST.name).touch()
    if args.keep:
        (folder / "evidence").touch()
    mock = folder / "fake"
    shutil.copyfile(here, mock)
    mock.chmod(0o755)
    dummy = folder / "only-dummy"
    dummy.mkdir()
    shutil.copyfile(studio / "lib/ardour9/backends/libdummy_audiobackend.so", dummy / "libdummy_audiobackend.so")
    for name in ("test_gui_inserts.py", "test_gui_hosts.py"):
        shutil.copyfile(tools / name, folder / name)
    env = dict(HOME=str(HOME), LANG="ru_RU.UTF-8", LC_ALL="ru_RU.UTF-8", XDG_RUNTIME_DIR="/test/runtime",
               XDG_DATA_HOME="/test/bridge-data", DAWLAB_WINDOWS_DATA_HOME=str(DATA),
               PATH="/xbin:/usr/bin", GDK_BACKEND="x11", ARDOUR_BACKEND_PATH=str(LIB / "backends"),
               LV2_PATH=str(LIB / "LV2"), XDG_SESSION_TYPE="x11", PYTHONDONTWRITEBYTECODE="1")
    cmd = ["bwrap", "--die-with-parent", "--unshare-net", "--unshare-pid", "--unshare-ipc", "--clearenv",
           "--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp", "--tmpfs", "/run",
           "--bind", folder, "/test", "--chdir", "/test"]
    for entry in ("/usr", "/etc", "/bin", "/lib", "/lib64"):
        if Path(entry).exists():
            cmd += ["--ro-bind", entry, entry]
    for part in ("etc", "lib", "share", "start.sh"):
        cmd += ["--ro-bind", studio / part, ROOT / part]
    cmd += ["--ro-bind", dummy, LIB / "backends", "--ro-bind", mock, HELPER,
            "--ro-bind", mock if args.after_install else folder / "disabled", SCANNER,
            "--ro-bind", tools / "test_gui.py", "/check.py", "--ro-bind", here, "/scenario.py"]
    for name in DISABLED:
        cmd += ["--ro-bind", folder / "disabled", LIB / name]
    if args.named:
        cmd += ["--ro-bind", mock, COMPAT]
    if args.pair:
        cmd += ["--ro-bind", mock, PAIR]
        del env["DAWLAB_WINDOWS_DATA_HOME"]
        env["XDG_DATA_HOME"] = str(DATA)
    elif (studio / "lib/ardour9" / PAIR.name).is_file():
        cmd += ["--ro-bind", folder / "disabled", PAIR]
    for name in ("xvfb-run", "Xvfb"):
        src = shutil.which(name)
        if not src:
            raise RuntimeError(f"Missing {name} in PATH")
        cmd += ["--ro-bind", src, "/xbin/" + name]
    for k, v in env.items():
        cmd += ["--setenv", k, v]
    cmd += ["xvfb-run", "-a", "-n", "225", "-s", "-screen 0 1920x1080x24 -nolisten tcp",
            "dbus-run-session", "--", "python3", "-B", "/check.py", "--inside", ROOT]
    # Keep the error concise. /check.py already prints the inner traceback.
    result = subprocess.run(cmd, timeout=120)
    if result.returncode:
        raise SystemExit(f"Private editor test failed ({result.returncode})")


def main():
    here = Path(__file__).resolve()
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("studio", type=Path, default=here.parent.parent.parent.parent / "DAW-Lab-Linux-45", nargs="?")
    parser.add_argument("--tools", type=Path, default=here.parent, help="Directory with the integrated GUI test helpers")
    parser.add_argument("--keep", type=Path, help="New directory for the synthetic session, logs and Xvfb evidence")
    parser.add_argument("--strict", action="store_true", help="Fail after all checks if the error dialog was blocked")
    parser.add_argument("--after-install", action="store_true", help="Verify successful and failed handoffs to a preview recorder")
    parser.add_argument("--pair", action="store_true", help="Verify paired VST2 discovery and one-shot launch with a recorder only")
    parser.add_argument("--named", action="store_true", help="Verify one-off prefix creation requests with inert helpers")
    if not __debug__:
        parser.error("Tests require assertions")
    args = parser.parse_args()
    if args.named:
        args.after_install = True
    if args.pair and args.after_install:
        parser.error("Use --pair and --after-install in separate runs")
    if args.keep:
        args.keep.mkdir(mode=0o700)
        isolated(args.studio.resolve(), args.tools.resolve(), args.keep.resolve(), args)
    else:
        with tempfile.TemporaryDirectory() as temp:
            isolated(args.studio.resolve(), args.tools.resolve(), Path(temp), args)


if __name__ == "__main__":
    if Path(__file__) in (HELPER, SCANNER, PAIR, COMPAT):
        sys.exit(fake(sys.argv[1:]))
    else:
        main()
