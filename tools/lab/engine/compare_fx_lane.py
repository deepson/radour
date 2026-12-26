#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Compare the two Threshold points and their raster with stock 9.8.
Use synthetic Studio at 200%, 240 samples/device px, same rulers, no snap.
Stock: set Ян / ACE Compressor Threshold to -12.5, show its automation
lane, draw at physical (1400,730) and (1620,746), save the scratch session.
Usage: compare_fx_lane.py stock.ardour stock.png plugins-report-folder
"""
from pathlib import Path
import sys
import xml.etree.ElementTree as ET
from PIL import Image


def events(path):
    item = ET.parse(path).find("Routes/Route[@name='Ян']/Processor[@unique-id='urn:ardour:a-comp']"
                               "//AutomationList[@automation-id='parameter-4']")
    if item is None or item.get("state") != "Play":
        return None
    return (item.get("time-domain"), item.get("interpolation-style"), item.findtext("events").split())


def trace(path, decoration):
    with Image.open(path) as source:
        assert source.size == (3840, 2016+decoration)
        pixels = source.convert("RGB").load()
    result = {}
    for x in range(778, 1606):
        if abs(x-1400)<14 or abs(x-1128)<4:
            continue
        def green(y):
            r,g,b = pixels[x, y+decoration]
            return g-max(r,b)
        y = max(range(667, 767), key=green)
        if green(y)>65:
            result[x] = y
    return result


if __name__ == "__main__":
    stock, screenshot, report = map(Path, sys.argv[1:])
    reference = events(stock)
    assert reference and len(reference[2]) == 6, reference
    found = [data for f in report.glob("dawlab-*/Studio/Studio.ardour") if (data := events(f))]
    assert len(found) == 2 and all(data == reference for data in found), found
    a, b = trace(screenshot, 0), trace(report/"curve-draw2.png", 56)
    xs = a.keys() & b.keys()
    assert len(xs) >= 760, (len(a), len(b), len(xs))
    error = max(abs(a[x]-b[x]) for x in xs)
    assert error <= 1, error
    print("PASS matching native Threshold lists", reference, len(xs), "columns, worst y delta", error, "device pixels")
