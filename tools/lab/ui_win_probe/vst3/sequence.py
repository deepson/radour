#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Check an already open editor inside the private Studio Xvfb namespace."""
from collections import namedtuple
from pathlib import Path
import subprocess
import sys
import time

Frame = namedtuple("Frame", "window width height x y left top bar pulse red mx my")


def require(ok, message):
    if not ok:
        raise RuntimeError(message)


def bar_pixels(width, percent):
    full = 316 * width // 360 - 44 * width // 360
    return (full * percent + 50) // 100


def command(*args):
    exe = Path(__file__).resolve().with_name("observe")
    p = subprocess.run([exe, *map(str, args)], text=True, stdout=subprocess.PIPE, timeout=3)
    if p.returncode == 4 and args == ("sample",):
        return None
    p.check_returncode()
    if args == ("sample",):
        return Frame(*map(int, p.stdout.split()))


def exercise(send=command, sleep=time.sleep, report=print, *, external=False):
    def stable(condition):
        last = None
        count = 0
        deadline = time.monotonic() + 6
        while time.monotonic() < deadline:
            f = send("sample")
            if f and condition(f):
                count = count + 1 if f == last else 1
                if count >= 4:
                    return f
            else:
                count = 0
            last = f
            sleep(.08)
        raise RuntimeError(f"No stable matching editor, last frame {last}")

    def press(f, x, y):
        send("click", f.left, f.top, f.width, x, y)

    def gain(f, x, y, percent):
        press(f, x, y)
        after = stable(lambda a: a.pulse != f.pulse)
        report(f"CLICK window={after.x},{after.y} editor={after.left},{after.top} "
               f"width={after.width} sent={x},{y} received={after.mx},{after.my} "
               f"delta={after.mx-x},{after.my-y} bar={after.bar}")
        require(after[:7] == f[:7] and after.red == 25 and (after.mx, after.my) == (x, y),
                "Window moved or Win32 received a different point")
        require(after.bar == bar_pixels(after.width, percent), "Wrong gain")
        return after

    def move(f):
        send("move")
        after = stable(lambda a: (a.x, a.y) != (f.x, f.y))
        require(after[:3] == f[:3] and after[7:] == f[7:] and
                (after.left - f.left, after.top - f.top) == (after.x - f.x, after.y - f.y),
                "Editor did not follow GTK movement")
        return after

    def resize(f, width, percent):
        mode = "XResizeWindow" if external else "button"
        report(f"REQUEST method={mode} from={f.width} to={width}")
        if external:
            send("resize", f.window, f.width, width)
        else:
            press(f, f.width // 2, f.height // 2)
        after = stable(lambda a: a.width == width)
        require(f.window == after.window and not after.red and
                after.height == (324 if width == 540 else 216) and
                after.bar == bar_pixels(after.width, percent), "Unexpected resize result")
        report(f"RESIZE method={mode} from={f.width} to={after.width} bar={after.bar}")
        return after

    f = stable(lambda a: a.width in (360, 383) and a.height == 216 and not a.red and
               a.bar == bar_pixels(a.width, 100))
    initial_width = f.width
    f = gain(f, 74, 64, 25)
    f = gain(f, 74, 64, 25)
    press(f, 124 * f.width // 360, 64)  # first pixel outside the button
    sleep(.4)
    require(stable(lambda a: True) == f, "Background click changed the editor")
    f = gain(move(f), 286, 64, 50)
    f = gain(resize(f, 540, 50), 429, 228, 100)
    f = gain(move(f), 111, 228, 75)
    f = resize(f, initial_width, 75)
    gain(f, 74, 152, 75)
    mode = "XResizeWindow" if external else "button"
    report(f"PASS private VST3 movement, {mode}, exact clicks and gain")


if __name__ == "__main__":
    if sys.argv[1:] != ["--execute"]:
        raise SystemExit("Only inside private Studio Xvfb with an open probe: sequence.py --execute")
    exercise()
