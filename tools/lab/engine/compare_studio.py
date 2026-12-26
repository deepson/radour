#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Check physical landmarks in real Studio screenshots. No resampling."""
import argparse
from pathlib import Path
import subprocess


class Shot:
    def __init__(self, path, title):
        size = subprocess.check_output(["magick", "identify", "-format", "%wx%h", path], text=True)
        if size != f"3840x{2016+title}":
            raise ValueError(f"{path}: unexpected {size}")
        self.data = subprocess.check_output(["magick", path, "-crop", f"3840x2016+0+{title}",
                                             "+repage", "-depth", "8", "rgb:-"])
        if len(self.data) != 3840 * 2016 * 3:
            raise ValueError(path)

    def rgb(self, x, y):
        p = (3840*y+x)*3
        return tuple(self.data[p:p+3])


def measure(editor, mixer):
    # Derive coordinates from actual colours. The two renderers use different
    # fonts, themes and border thicknesses. Only compare geometric landmarks.
    def red(rgb):
        r,g,b = rgb
        return r > 110 and r > 2*g and r > 2*b

    def change(x, y):
        return editor.rgb(x,y) != editor.rgb(x-1,y)

    def voice(y):
        return red(editor.rgb(301,y))

    start = next(x for x in range(600,680) if max(editor.rgb(x,360)) > 150 and change(x+1,360))
    ticks = [x for x in range(start+2,1070) if change(x,360) and not change(x-1,360)]
    cursor = next(x for x in range(680,1600) if red(editor.rgb(x,360)))
    top = next(y for y in range(380,550) if voice(y))
    # Header colour includes a border in GTK. Use the first neutral lane.
    bottom = next(y for y in range(top+20,680) if max(editor.rgb(780,y)) < 30)
    left = next(x for x in range(1050,1130) if change(x,533))
    right = next(x for x in range(1320,1250,-1) if change(x,533))
    first = next(x for x in range(540,660) if red(mixer.rgb(x,240)))
    last = next(x for x in range(860,740,-1) if mixer.rgb(x,240)[0] > mixer.rgb(x,240)[1]*2)
    master = next(x for x in range(3501,3720) if mixer.rgb(x,240) != mixer.rgb(x-1,240)
                  and mixer.rgb(x+2,240)[2] > mixer.rgb(x+2,240)[0])
    return dict(origin=start, grid=ticks, playhead=cursor, track_top=top,
                track_bottom=bottom, region=[left,right], strip=first,
                strip_width=last-first+1, master=master)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("stock", type=Path, help="directory with stock-editor.png and stock-mixer.png")
    parser.add_argument("gpui", type=Path, help="--parity report directory")
    args = parser.parse_args()
    stock = measure(Shot(args.stock/"stock-editor.png",0),Shot(args.stock/"stock-mixer.png",0))
    gpui = measure(Shot(args.gpui/"editor.png",56),Shot(args.gpui/"mixer.png",56))
    print("Ardour 9.8",stock)
    print("GPUI      ",gpui)
    if stock != gpui or stock["region"] != [1088,1308] or stock["playhead"] != 1128:
        raise SystemExit("Studio geometry differs")
    print("PASS Studio geometry at 200%, 240 samples/device px")


if __name__ == "__main__":
    main()
