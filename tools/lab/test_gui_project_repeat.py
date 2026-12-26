#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Exercise Ctrl+Alt+Insert on coincident ASS lines in a private Xvfb/Dummy project."""
import argparse
import base64
import ctypes
import os
from pathlib import Path
import runpy
import select
import shutil
import tempfile
import time
import xml.etree.ElementTree as ET

SESSION = Path("/test/Studio/Studio.ardour")
STATE = SESSION.with_name("instant.xml")
AUDIO = SESSION.parent / "interchange/Studio/audiofiles"
PENDING = SESSION.with_suffix(".pending")
NIKA, YAN = 371, 537
NEXT = "Control_L+Alt_L+Page_Down"
PREV = "Control_L+Alt_L+Page_Up"
REPEAT = "Control_L+Alt_L+Insert"
ASS = """[Events]
Format: Start, End, Name, Text
Dialogue: 0:00:03.00,0:00:03.80,Ника,Начало
Dialogue: 0:00:06.00,0:00:06.90,Ника,Короткая
Dialogue: 0:00:06.00,0:00:08.20,Ян,Одновременно, но дольше
Dialogue: 0:00:10.00,0:00:11.80,Ника,Ещё раз
Dialogue: 0:00:13.00,0:00:13.60,Ян,Финал
""".encode()


def prepare():
    if (__file__ != "/scenario.py" or Path.cwd() != Path("/test") or os.getenv("HOME") != "/test/home"
            or Path("/dev/snd").exists() or not os.getenv("DISPLAY", "").startswith(":")):
        raise RuntimeError("Run via the isolated Xvfb/Dummy launcher")
    tree = ET.parse(SESSION)
    for option in ("auto-play", "auto-return"):
        tree.find(f"Config/Option[@name='{option}']").set("value", "0")
    doc = tree.find("Extra/DAWLabSubtitles")
    source = SESSION.with_suffix(".ass")
    source.write_bytes(ASS)
    doc.attrib.update({"source": str(source), "lead-ms": "1750", "offset-ms": "250"})
    doc.find("Chunk").text = base64.b64encode(ASS).decode()
    for name, lead in (("Ника", "1000"), ("Ян", "500")):
        uid = tree.find(f"Routes/Route[@name='{name}']").get("id")
        doc.find(f"Track[@id='{uid}']").attrib.update({"pattern": f"^{name}$", "lead-ms": lead})
    tree.write(SESSION, encoding="utf-8")
    state = ET.parse(STATE)
    state.find("Editor").attrib.update({"zoom": "480", "left-frame": "0", "playhead": "0",
                                        "follow-playhead": "0", "lab-smooth-follow": "0"})
    state.write(STATE, encoding="utf-8")


def audio():
    # Keep even zero-length files. Record-enable may reserve empty files before a take.
    return {p.name: (s.st_ino, s.st_size, s.st_mtime_ns) for p in AUDIO.iterdir()
            if p.suffix.lower() == ".wav" for s in [p.stat()]}


def watch_audio():
    # Also catch a short take created and removed between two directory snapshots.
    libc = ctypes.CDLL(None, use_errno=True)
    fd = libc.inotify_init1(os.O_CLOEXEC | os.O_NONBLOCK)
    if fd < 0:
        raise OSError(ctypes.get_errno(), "inotify_init1")
    # IN_MODIFY | IN_MOVED_FROM | IN_MOVED_TO | IN_CREATE | IN_DELETE
    mask = 0x02 | 0x40 | 0x80 | 0x100 | 0x200
    if libc.inotify_add_watch(fd, os.fsencode(AUDIO), mask) < 0:
        os.close(fd)
        raise OSError(ctypes.get_errno(), "inotify_add_watch")
    return fd


def check_session(tree, auto=False, armed=False):
    assert tree.find("Config/Option[@name='auto-play']").get("value") == str(int(auto))
    assert base64.b64decode(tree.findtext("Extra/DAWLabSubtitles/Chunk"), validate=True) == ASS
    active = [r.get("name") for r in tree.findall("Routes/Route")
              if r.find("Controllable[@name='rec-enable'][@value='1']") is not None]
    assert active == (["Ника"] if armed else []), active
    for name in ("Ника", "Ян"):
        pid = tree.find(f"Routes/Route[@name='{name}']").get("audio-playlist")
        assert not tree.findall(f"Playlists/Playlist[@id='{pid}']/Region"), name
        assert not tree.findall(f"Sources/Source[@captured-for='{name}']"), name


def exercise(proc, x, xt, d, key):
    ui = runpy.run_path("/test/test_gui_inserts.py")["Mixer"](proc, x, xt, d, key, legacy=False)

    def cursor():
        # Below the triangles drawn for range selection, 1 px per centisecond.
        pos = ui.pixels(305, 160, 1610, 1).find(bytes((0, 0, 241)))
        return 305 + pos // 4 if pos >= 0 else None

    origin = cursor()
    assert origin is not None

    def parked(cs, event, duration=.16):
        target = range(origin + cs - 1, origin + cs + 2)
        try:
            ui.wait(lambda: cursor() in target, event)
        except TimeoutError:
            raise AssertionError(f"{event}: expected x={origin+cs}, actual x={cursor()}")
        until = time.monotonic() + duration
        while time.monotonic() < until:
            got = cursor()
            assert got in target, (event, origin + cs, got)
            time.sleep(.025)

    def press(shortcut, cs):
        key(shortcut)
        parked(cs, shortcut)

    def track(y):
        ui.click(193, y)
        ui.move(1355, 678)

    original = audio()
    track(NIKA)
    press("Alt_L+Page_Down", 200)
    press(REPEAT, 200)  # A local anchor alone cannot select a project line.
    press(NEXT, 150)
    press(NEXT, 450)  # Ника, first of two coincident cues
    track(YAN)
    press("Alt_L+Page_Down", 550)
    press(REPEAT, 450)
    press(NEXT, 450)  # Ян, second cue, same start
    track(NIKA)
    press("Alt_L+Insert", 200)
    press(REPEAT, 450)
    press(NEXT, 850)
    press(PREV, 450)
    print("PASS  independent project and role anchors, both cues at 6 s, project lead and offset", flush=True)

    ui.click(origin + 650, 141)  # Explicit ruler seek inside both overlapping cues.
    ui.move(1355, 678)
    parked(650, "manual locate")
    press(REPEAT, 650)
    press("Alt_L+Insert", 650)
    press(NEXT, 850)
    press(PREV, 450)  # Ян again. Keep this project row while stepping only on Ника.
    press("Alt_L+Page_Down", 500)
    press("Alt_L+Page_Down", 900)
    print("PASS  ruler cleared both anchors, project row reselected independently", flush=True)

    key("Control_L+7")  # Auto Play makes an unguarded locate capable of starting a take.
    check_session(ui.save(), auto=True)
    ui.click(252, 316)
    ui.move(1355, 678)
    assert not PENDING.exists()
    key("Shift_L+r")
    ui.wait(PENDING.exists, "armed transport")
    check_session(ET.parse(PENDING), auto=True, armed=True)
    armed_media = audio()
    fd = watch_audio()
    try:
        key(REPEAT)
        parked(900, "armed repeat must be blocked", .9)
        assert not select.select([fd], [], [], 0)[0], "audio directory changed during armed repeat"
    finally:
        os.close(fd)
    assert audio() == armed_media, (armed_media, audio())
    check_session(ET.parse(PENDING), auto=True, armed=True)
    print("PASS  Record Arm plus Auto Play refused Ctrl+Alt+Insert, no new or changed WAV", flush=True)

    key("Shift_L+r")
    key(REPEAT)
    ui.wait(lambda: cursor() in range(origin + 450, origin + 490), "Auto Play from 4.50 s")
    for cs in (550, 700, 870):
        ui.wait(lambda: cursor() in range(origin + cs, origin + cs + 80), f"roll through {cs} cs", timeout=4)
    key("space")
    time.sleep(.3)
    key("Control_L+7")
    ui.click(252, 316)
    ui.move(1355, 678)
    press(REPEAT, 450)
    press("Control_L+Alt_L+Home", 450)
    check_session(ui.save())
    ui.close()
    tree = ET.parse(SESSION)
    check_session(tree)
    assert audio() == original, (original, audio())
    editor = ET.parse(STATE).find("Editor")
    assert int(editor.get("playhead")) == 216000, editor.get("playhead")
    ticks = int(tree.find("TempoMap").get("superclocks-per-second"))
    span, = editor.findall("Selection/TimelineRange")
    # Only Ян ends at 8.20 + 0.25 s. A timestamp-only repeat would select Ника.
    assert span.get("start") == f"a{625*ticks//100}" and span.get("end") == f"a{845*ticks//100}", span.attrib
    print("PASS  after roll, exact project line Ян [6.25, 8.45), parked at 4.50 s, no new sources or WAV")


if __name__ == "__main__":
    from test_gui import run_isolated

    here = Path(__file__).resolve()
    cli = argparse.ArgumentParser(description=__doc__)
    if not __debug__:
        cli.error("Assertions required")
    cli.add_argument("studio", type=Path, default=here.parents[3] / "Studio", nargs="?")
    cli.add_argument("--keep", type=Path, help="New directory for a disposable project and logs")
    args = cli.parse_args()

    def run(folder):
        helper = here.with_name("test_gui_inserts.py")
        shutil.copyfile(helper, folder / helper.name)
        run_isolated(args.studio.resolve(strict=True), folder, here, timeout=100)

    if args.keep:
        args.keep.mkdir(mode=0o700)
        run(args.keep.resolve())
    else:
        with tempfile.TemporaryDirectory() as folder:
            run(Path(folder))
