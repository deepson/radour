#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Probe manual playhead commands inside a long cue in a disposable Xvfb/Dummy project."""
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
SRT = """1
00:00:03,200 --> 00:00:07,200
Ника: Длинная

2
00:00:04,000 --> 00:00:05,500
Ника: Первая

3
00:00:04,000 --> 00:00:06,200
Ника: Вторая

4
00:00:11,500 --> 00:00:12,500
Ника: Следующая
"""


def prepare():
    if __file__ != "/scenario.py" or Path.cwd() != Path("/test") or os.getenv("HOME") != "/test/home":
        raise RuntimeError("Run via the isolated Xvfb launcher")
    tree = ET.parse(SESSION)
    tree.find("Config/Option[@name='auto-play']").set("value", "0")
    tree.find("Config/Option[@name='timecode-format']").set("value", "timecode_30")
    doc = tree.find("Extra/DAWLabSubtitles")
    doc.set("source", str(SESSION.with_suffix(".srt")))
    doc.find("Chunk").text = base64.b64encode(SRT.encode()).decode()
    for settings in [doc, *doc.findall("Track")]:
        settings.set("lead-ms", "1000")
    tree.write(SESSION, encoding="utf-8")
    path = SESSION.with_name("instant.xml")
    state = ET.parse(path)
    state.find("Editor").attrib.update({"zoom": "480", "left-frame": "0", "playhead": "0",
                                        "follow-playhead": "0", "lab-smooth-follow": "0"})
    state.write(path, encoding="utf-8")


def exercise(proc, x, xt, d, key):
    ui = runpy.run_path("/test/test_gui_inserts.py")["Mixer"](proc, x, xt, d, key, legacy=False)

    def cursor():
        offset = ui.pixels(305, 160, 1610, 1).find(bytes((0, 0, 241)))
        return 305 + offset // 4 if offset >= 0 else None

    origin = cursor()
    assert origin is not None

    def parked(*choices):
        # 48 kHz at 480 samples/pixel, positions in centiseconds.
        def reached():
            x = cursor()
            return x is not None and any(abs(x - origin - cs) <= 1 for cs in choices)
        ui.wait(reached, f"playhead {choices} cs")
        time.sleep(.15)
        assert reached(), (choices, cursor(), origin)
        return min(choices, key=lambda cs: abs(cursor() - origin - cs))

    ui.click(193, 371)  # Ника
    key("Alt_L+Page_Down")
    parked(220)
    key("KP_Divide")
    key("6")
    key("Escape")  # Cancelling an edit must retain the cue at 3.20.
    parked(220)
    for expected in (300, 300, 1050):
        key("Alt_L+Page_Down")
        parked(expected)
    print("PASS  cancelled edit, then two individually reachable cues at 4.00 s", flush=True)

    stale = []
    for gesture in ("Editor/set-playhead", "Transport/focus-on-clock"):
        key("Home")
        parked(0)
        key("Alt_L+Page_Down")
        parked(220)
        if gesture == "Editor/set-playhead":
            ui.move(origin + 660, 350)
            key("p")
        else:
            ui.move(1355, 678)
            key("KP_Divide")
            for digit in "00000618":  # 00:00:06:18 at 30 fps
                key(digit)
            key("Return")
        parked(660)
        key("Alt_L+Page_Down")
        observed = parked(300, 1050)
        if observed == 300:
            stale.append(gesture)
        print(f"{gesture}  2.20 -> 6.60 -> {observed / 100:.2f} s (expected 10.50)", flush=True)
    ui.close()
    Path("stale.txt").write_text("\n".join(stale))


if __name__ == "__main__":
    from test_gui import run_isolated

    here = Path(__file__).resolve()
    root = here.parents[2]
    default = root / "local/Studio" if (root / "local/Studio/start.sh").exists() else root.parent / "Studio"
    parser = argparse.ArgumentParser(description=__doc__)
    if not __debug__:
        parser.error("Assertions required")
    parser.add_argument("--keep", type=Path, help="New directory for an isolated project and logs")
    parser.add_argument("--require-fix", action="store_true", help="Exit 3 on either stale cue")
    parser.add_argument("studio", type=Path, default=default, nargs="?")
    args = parser.parse_args()

    def run(folder):
        helper = here.with_name("test_gui_inserts.py")
        shutil.copyfile(helper, folder / helper.name)
        run_isolated(args.studio.resolve(), folder, here)
        stale = (folder / "stale.txt").read_text().splitlines()
        if stale:
            print("STALE  " + ", ".join(stale))
            if args.require_fix:
                raise SystemExit(3)

    if args.keep:
        args.keep.mkdir(mode=0o700)
        run(args.keep.resolve())
    else:
        with tempfile.TemporaryDirectory() as folder:
            run(Path(folder))
