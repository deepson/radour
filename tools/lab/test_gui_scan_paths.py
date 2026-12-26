#!/usr/bin/python3 -I
# SPDX-License-Identifier: GPL-3.0-or-later
"""Exercise the real Windows profile dialog in a private bwrap/Xvfb/Dummy editor."""
import argparse
import ctypes as c
import hashlib
import json
import os
from pathlib import Path
import runpy
import shlex
import shutil
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET


ROOT = Path("/studio")
LIB = ROOT / "lib/ardour9"
HELPER = LIB / "dawlab-scan-windows"
HOME = Path("/test/home")
DATA = Path("/test/Исходные данные")
WINE = Path("/test/Wine 9 'тест' $HOME/bin/wine")
PREFIX = DATA / "dawlab9/windows/default/pfx"
CONFIG = HOME / ".config/dawlab9/config"
SESSION = Path("/test/Studio/Studio.ardour")
CALLS = Path("/test/calls.jsonl")
SCAN = "Профиль Windows VST"
CONFIRM = "Добавить обёртки в поиск Ardour?"
OLD = {"plugin-path-lxvst": "/test/user/VST2:/test/ещё один/VST2",
       "plugin-path-vst3": "/test/user/VST3:/test/ещё один/VST3",
       "plugin-path-vst": "/test/unrelated/windows"}
STARTUP_POLLS = 180


def layout():
    key = hashlib.sha256(b"\0".join(os.fsencode(p) for p in (ROOT, PREFIX, WINE))).hexdigest()
    base = DATA / "dawlab9/windows/scan" / key
    profile = base / ("rev-" + "7" * 32)
    scan = {"vst2": str(profile / "home/.vst/yabridge"), "vst3": str(profile / "home/.vst3/yabridge")}
    return base, profile, scan


def fake(args):
    """The only installed scanner in the namespace. No binaries or wrappers are created."""
    assert os.getenv("HOME") == str(HOME) and os.getenv("XDG_DATA_HOME") == str(DATA)
    assert Path("/test/isolated").is_file() and not Path("/dev/snd").exists()
    assert args in (["--wine", str(WINE)], ["--wine", str(WINE), "--sync"]), args
    sync = args[-1] == "--sync"
    base, profile, scan = layout()
    cursor = base / "current.json"
    sources = {"vst2": [str(PREFIX / "drive_c/VST2")], "vst3": [str(PREFIX / "drive_c/VST3")]}
    result = dict(schema=1, ok=True, activated=sync, dry_run=not sync, root=str(ROOT),
                  wine=str(WINE), prefix=str(PREFIX), candidates=2, sources=sources,
                  active_file=str(cursor), plugins=0, profile=None, scan={})
    if sync:
        base.mkdir(mode=0o700, parents=True)
        for folder in scan.values():
            Path(folder).mkdir(parents=True)
        manifest = dict(profile=str(profile), root=str(ROOT), scan=scan, plugins=2,
                        environment={"WINEPREFIX": str(PREFIX), "WINELOADER": str(WINE)})
        raw = json.dumps(manifest, ensure_ascii=False).encode()
        (profile / "profile.json").write_bytes(raw)
        cursor.write_text(json.dumps(dict(schema=1, plugins=2, profile=str(profile), scan=scan,
                                          sha256=hashlib.sha256(raw).hexdigest())))
    if cursor.exists():
        result.update(json.loads(cursor.read_bytes()))
    print(json.dumps(result), flush=True)
    with CALLS.open("a") as out:
        print(json.dumps(args), file=out)


def prepare():
    if (__file__ != "/scenario.py" or Path.cwd() != Path("/test") or os.getenv("HOME") != str(HOME)
            or not Path("/test/isolated").is_file() or not os.getenv("DISPLAY", "").startswith(":")):
        raise RuntimeError("Only the private Xvfb/Dummy namespace may prepare this fixture")
    assert not Path("/dev/snd").exists()
    assert [f.name for f in (LIB / "backends").iterdir()] == ["libdummy_audiobackend.so"]
    assert HELPER.read_bytes() == Path(__file__).read_bytes()
    assert not any((LIB / name).stat().st_mode & 0o111 for name in DISABLED)
    assert not (ROOT / "runtime").exists() and not CONFIG.exists()
    # CLI lives in the same private mount namespace. Only the Dummy backend
    # is available. The project is created from scratch, without any demo.
    seed = Path("/test/seed")
    seed.mkdir()
    env = dict(HOME=str(seed), LANG="C", PATH="/usr/bin:/bin", LD_LIBRARY_PATH=str(LIB),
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
    config = ET.fromstring("""<Ardour>
<Config><Option name="hide-dummy-backend" value="0"/></Config>
<Extra><AudioMIDISetup><EngineStates>
<State backend="None (Dummy)" driver="Normal Speed" device="Silence" input-device="" output-device="" sample-rate="48000" buffer-size="1024" n-periods="0" input-latency="0" output-latency="0" lm-input="" lm-output="" active="1" use-buffered-io="0" midi-option="1 in, 1 out, Silence" lru="1"><MIDIDevices/></State>
</EngineStates></AudioMIDISetup></Extra></Ardour>""")
    for name, value in OLD.items():
        ET.SubElement(config.find("Config"), "Option", name=name, value=value)
        for directory in value.split(":"):
            Path(directory).mkdir(parents=True)
    ET.ElementTree(config).write(CONFIG, encoding="utf-8")
    WINE.parent.mkdir(parents=True)
    WINE.write_text("Non-executable test data")
    WINE.chmod(0o600)
    for kind in ("VST2", "VST3"):
        (PREFIX / "drive_c" / kind).mkdir(parents=True)
    CONFIG.with_name("plugin-hosts.ini").write_text(
        "[Policy]\nversion=1\ngeneration=00acb062-c023-438e-834a-e791c5769222\n"
        f"[Defaults]\nhost=Auto\nwine={WINE}\nprefix=\ndxvk=false\nvkd3d=false\n")


def settings():
    tree = ET.parse(CONFIG)
    return {name: tree.find(f"Config/Option[@name='{name}']").get("value") for name in OLD}


def exercise(proc, x, xt, d, key):
    hosts = runpy.run_path("/test/test_gui_hosts.py")
    mixer = runpy.run_path("/test/test_gui_inserts.py")

    def snapshot(name):
        if Path("evidence").exists() and shutil.which("magick"):
            subprocess.run(["magick", "import", "-window", "root", name + ".png"], timeout=8, check=True)

    class Editor(mixer["Mixer"]):
        changed_session = False
        allow_prompt = False

        def dirty(self):
            return any(w.title.startswith("*Studio") for w in self.windows())

        def close(self):
            if not self.dirty():
                return super().close()
            # 753acb3: the global path setters mark even a clean
            # Session dirty. Exercise persistence without saving it.
            assert self.allow_prompt, "Unexpected dirty session outside registration"
            self.changed_session = True
            key("Control_L+q")
            prompt = self.window(lambda w: w.title == "Сессия не сохранена", "unsaved Studio")
            assert 360 < prompt.w < 550 and 140 < prompt.h < 240
            snapshot("unsaved")
            print("WARN  registering global paths marked clean Studio dirty. Choosing «Просто выйти».", flush=True)
            self.click(prompt.x + prompt.w // 2, prompt.y + prompt.h - 23)
            assert self.proc.wait(timeout=12) == 0

    ui = Editor(proc, x, xt, d, key, legacy=False)
    policy = hosts["POLICY"].read_bytes()
    session = SESSION.read_bytes()

    def dialog(title):
        return ui.window(lambda w: w.title == title, title)

    def closed(title):
        ui.wait(lambda: all(w.title != title for w in ui.windows()), f"close {title}")

    def open_scan():
        assert not ui.dirty(), "Expected an initially clean synthetic project"
        ui.click(325, 12)
        ui.window(lambda w: abs(w.x - 308) < 12 and w.h > 400, "Окна")
        key("End")
        for _ in range(10):
            key("Up")
        key("Return")
        dialog(hosts["DIALOG"])
        key("Alt_L+s")
        return dialog(SCAN)

    def click(win, x, from_bottom):
        ui.click(win.x + x, win.y + win.h - from_bottom)

    def bright(win, x, bottom=59):
        # Foreground pixels in the middle of the button's label. Avoid
        # borders and the cursor so disabled controls cannot match.
        pixels = ui.pixels(win.x + x - 28, win.y + win.h - bottom - 7, 56, 14)
        return sum(v > 155 for v in pixels[1::4])

    def calls():
        lines = CALLS.read_bytes().splitlines(keepends=True) if CALLS.exists() else []
        return [json.loads(line) for line in lines if line.endswith(b"\n")]

    def preview(first=False):
        win = open_scan()
        ui.wait(lambda: bright(win, 46) > 20, "preview ready")
        assert bright(win, 345) < 10 and bright(win, 350, 119) < 10
        key("space")
        ui.wait(lambda: len(calls()) == len(expected_calls) + 1, "read-only preview")
        expected_calls.append(["--wine", str(WINE)])
        assert calls() == expected_calls
        ui.wait(lambda: bright(win, 180) > 20, "sync enabled after discovery")
        if first:
            assert not (base / "current.json").exists()
            assert bright(win, 350, 119) < 10 and bright(win, 345) < 10
            snapshot("preview")
            click(win, 180, 59)
            ui.wait(lambda: len(calls()) == 2, "explicit sync")
            expected_calls.append(["--wine", str(WINE), "--sync"])
            assert calls() == expected_calls
        ui.wait(lambda: bright(win, 350, 119) > 20 and bright(win, 345) > 20,
                "copy launch command and register enabled")
        assert not ui.dirty()
        if first:
            snapshot("activated")
        return win

    def confirmation_window():
        dialog(CONFIRM)
        ui.move(1355, 678)
        # YTK can grow the window on its first layout pass. Query the
        # actual right edge after mapping, before aiming at Apply.
        def painted():
            win = next((w for w in ui.windows() if w.title == CONFIRM), None)
            if win and bright(win, win.w - 82, 20) > 20:
                return win
        return ui.wait(painted, "confirmation action visible")

    def warning_lines(win):
        # The multiline safety note lies between the scroll area and
        # the action row. Count bands of visible glyphs at its left edge.
        width = 260
        pixels = ui.pixels(win.x + 4, win.y + win.h - 114, width, 72)[1::4]
        bands = []
        for y in range(72):
            row = pixels[y * width:(y + 1) * width]
            if sum(v > 155 for v in row) < 6:
                continue
            if not bands or y - bands[-1][-1] > 4:
                bands.append([])
            bands[-1].append(y)
        return sum(len(band) >= 4 for band in bands)

    def copy(win, px):
        click(win, px, 119)
        target = x.XCreateSimpleWindow(d, ui.root, 0, 0, 1, 1, 0, 0, 0)
        prop = x.XInternAtom(d, b"DAWLAB_PATHS_TEST", 0)
        utf8 = x.XInternAtom(d, b"UTF8_STRING", 0)
        selection = x.XInternAtom(d, b"CLIPBOARD", 0)
        assert target and x.XGetSelectionOwner(d, selection)
        x.XConvertSelection(d, selection, utf8, prop, target, 0)
        x.XFlush(d)

        def received():
            fmt, kind, n, left, data = c.c_int(), c.c_ulong(), c.c_ulong(), c.c_ulong(), c.c_void_p()
            assert x.XGetWindowProperty(d, target, prop, 0, 65536, 0, 0, c.byref(kind),
                                        c.byref(fmt), c.byref(n), c.byref(left), c.byref(data)) == 0
            if data.value:
                try:
                    assert kind.value == utf8 and fmt.value == 8 and left.value == 0
                    return c.string_at(data, n.value).decode()
                finally:
                    x.XFree(data)
        try:
            return ui.wait(received, "private X11 clipboard")
        finally:
            x.XDestroyWindow(d, target)

    def close_windows():
        key("Escape")
        closed(SCAN)
        key("Escape")
        closed(hosts["DIALOG"])
        ui.move(1355, 678)

    def notice(name):
        info = ui.window(lambda w: 200 < w.w < 1100 and 90 < w.h < 300 and not w.title,
                         "Ardour path registration notice")
        snapshot(name)
        assert not any(w.title == CONFIRM for w in ui.windows())
        key("Return")
        ui.wait(lambda: info not in ui.windows(), "dismiss notice")

    def restart(expected):
        close_windows()
        ui.allow_prompt = expected != OLD
        if Path("reopen.log").exists():
            Path("reopen.log").rename("after-cancel.log")
        ui.reopen()
        ui.allow_prompt = False
        assert settings() == expected, settings()
        assert hosts["POLICY"].read_bytes() == policy
        assert SESSION.read_bytes() == session
        assert "CRITICAL" not in Path("reopen.log").read_text(errors="replace")

    expected_calls = []
    base, profile, scan = layout()
    after = OLD.copy()
    after["plugin-path-lxvst"] += ":" + scan["vst2"]
    after["plugin-path-vst3"] += ":" + scan["vst3"]
    try:
        assert settings() == OLD
        win = preview(first=True)
        assert copy(win, 65) == scan["vst2"]
        assert copy(win, 200) == scan["vst3"]
        command = copy(win, 350)
        sha = hashlib.sha256((profile / "profile.json").read_bytes()).hexdigest()
        args = [str(LIB / "dawlab-launch-windows"), "--wine", str(WINE),
                "--prefix", str(PREFIX), "--launch", "--confirm-sha256", sha]
        # Parse but never evaluate or run the clipboard. shlex alone
        # would miss unprotected dollar expansion in a double-quoted word.
        assert shlex.split(command) == args, command
        assert command == " ".join("'" + arg.replace("'", "'\\''") + "'" for arg in args), command
        print("PASS  preview, sync, both paths and quoted command on private clipboard", flush=True)
        click(win, 345, 59)
        cancel = confirmation_window()
        note = [warning_lines(cancel)]
        snapshot("cancel-default")
        key("Return")  # default must cancel
        closed(CONFIRM)
        restart(OLD)
        print("PASS  default cancel, restart and prior native paths", flush=True)
        win = preview()
        click(win, 345, 59)
        confirmation = confirmation_window()
        note.append(warning_lines(confirmation))
        print("Observed confirmation warning lines", note, flush=True)
        if min(note) < 2:
            print("WARN  trusted-folder warning does not wrap onto a visible second line", flush=True)
        assert not ui.dirty()
        snapshot("confirm")
        click(confirmation, confirmation.w - 85, 20)
        closed(CONFIRM)
        notice("applied")
        restart(after)
        print("PASS  explicit registration, restart and both native path lists", flush=True)
        win = preview()
        click(win, 345, 59)
        notice("unchanged")  # No confirmation when the paths are already registered.
        close_windows()
        ui.close()
        assert settings() == after and calls() == expected_calls
        assert hosts["POLICY"].read_bytes() == policy and SESSION.read_bytes() == session
        for log in ("gui.log", "after-cancel.log", "reopen.log"):
            assert "CRITICAL" not in Path(log).read_text(errors="replace"), log
        assert not any(list(Path(folder).iterdir()) for folder in scan.values())
        assert not Path("/test/bridge-data/dawlab9/windows").exists()
        assert not WINE.stat().st_mode & 0o111
        print("PASS  no duplicates, no extra sync, unchanged session and policy", flush=True)
        if Path("strict").exists():
            assert not ui.changed_session and min(note) >= 2, (ui.changed_session, note)
        if Path("strict-clean").exists():
            assert not ui.changed_session, "Applying global paths dirtied the session"
    except BaseException:
        snapshot("scenario-failure")
        raise
    finally:
        if ui.proc is not proc and ui.proc.poll() is None:
            ui.proc.terminate()
            ui.proc.wait(timeout=8)


DISABLED = ("dawlab-launch-windows", "dawlab-windows-vst", "dawlab-installer")


def isolated(studio, tools, folder, args):
    # The standard run_isolated binds the entire installation. Use the same
    # /check.py X11 harness but expose just these read-only components, with
    # an inert substitute for every Windows entry point and no runtime.
    here = Path(__file__).resolve()
    (folder / "runtime").mkdir(mode=0o700)
    (folder / "home").mkdir(mode=0o700)
    (folder / "isolated").touch(mode=0o600)
    (folder / "disabled").touch(mode=0o600)
    if args.keep:
        (folder / "evidence").touch()
    if args.strict:
        (folder / "strict").touch()
    if args.strict_clean:
        (folder / "strict-clean").touch()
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
               XDG_SESSION_TYPE="x11", PYTHONDONTWRITEBYTECODE="1")
    cmd = ["bwrap", "--die-with-parent", "--unshare-net", "--unshare-pid", "--unshare-ipc", "--clearenv",
           "--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp", "--tmpfs", "/run",
           "--bind", folder, "/test", "--chdir", "/test"]
    for entry in ("/usr", "/etc", "/bin", "/lib", "/lib64"):
        if Path(entry).exists():
            cmd += ["--ro-bind", entry, entry]
    for part in ("etc", "lib", "share", "start.sh"):
        cmd += ["--ro-bind", studio / part, ROOT / part]
    cmd += ["--ro-bind", dummy, LIB / "backends", "--ro-bind", mock, HELPER,
            "--ro-bind", tools / "test_gui.py", "/check.py", "--ro-bind", here, "/scenario.py"]
    for name in DISABLED:
        cmd += ["--ro-bind", folder / "disabled", LIB / name]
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
    parser.add_argument("studio", type=Path, default=here.parent.parent.parent.parent / "Studio", nargs="?")
    parser.add_argument("--tools", type=Path, default=here.parent, help="Directory with the integrated GUI test helpers")
    parser.add_argument("--keep", type=Path, help="New directory for the synthetic session, logs and Xvfb evidence")
    parser.add_argument("--strict", action="store_true", help="Fail after all checks on either known UX defect")
    parser.add_argument("--strict-clean", action="store_true", help="Fail after all checks if registration dirtied Studio")
    if not __debug__:
        parser.error("Tests require assertions")
    args = parser.parse_args()
    if args.keep:
        args.keep.mkdir(mode=0o700)
        isolated(args.studio.resolve(), args.tools.resolve(), args.keep.resolve(), args)
    else:
        with tempfile.TemporaryDirectory() as temp:
            isolated(args.studio.resolve(), args.tools.resolve(), Path(temp), args)


if __name__ == "__main__":
    if Path(__file__) == HELPER:
        fake(sys.argv[1:])
    else:
        main()
