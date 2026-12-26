#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Проверка двух пар архивов seek_latency.py без сборки и запуска декодера."""
from bisect import bisect_right
import csv
from pathlib import Path
import sys

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent))
from seek_latency import FIELDS, HERE, schedule


def expected(size, count, before):
    # Reconstruct the muxed timeline independently of the archived ffprobe data.
    for variable, name in ((False, "fixed.mp4"), (True, "variable.mkv")):
        if variable:
            # setpts at 30000/1001 fps, nearest millisecond in MKV, +3 seconds.
            ticks = (n + n // 3 + 60 * (n >= 360) for n in range(720))
            pts = [3000 + (tick * 1001 + 15) // 30 for tick in ticks]
            rate = 1000
        else:
            pts = [n * 1001 for n in range(720)]
            rate = 30000
        starts = [((p - pts[0]) * 1_000_000 + rate - 1) // rate for p in pts]
        previous = None
        requests = schedule(starts, [0, 240, 480], variable, 42, count)
        for trial, (phase, us) in enumerate(requests):
            index = max(0, bisect_right(starts, us) - 1)
            redraw = index != previous or (before and phase == "held_frame")
            yield (name, size, 42, f"1/{rate}", pts[0], trial, phase, us, pts[index],
                   pts[index], index, index, index % 240, int(redraw), None, 1)
            previous = index


def check(path, size, count, before):
    with path.open(encoding="utf-8", newline="") as stream:
        rows = csv.reader(stream, strict=True)
        if next(rows, []) != list(FIELDS):
            raise ValueError(f"{path}: неверный заголовок")
        total = 0
        for want in expected(size, count, before):
            row = next(rows, [])
            total += 1
            if len(row) != len(FIELDS):
                raise ValueError(f"{path}:{total + 1}: нет строки или неверное число полей")
            for key, actual, value in zip(FIELDS, row, want, strict=True):
                if key == "render_ns":
                    if not (actual.isascii() and actual.isdecimal()):
                        raise ValueError(f"{path}:{total + 1}: неверное время {actual!r}")
                elif actual != str(value):
                    raise ValueError(f"{path}:{total + 1}: {key}={actual!r}, ожидалось {value}")
        if next(rows, None) is not None:
            raise ValueError(f"{path}: лишние строки после {total} запросов")
    return total


def test_archives():
    for prefix, size, count in (("seek", "640x360", 32), ("seek_4k", "3840x2160", 8)):
        for version in ("before", "after"):
            path = HERE / f"{prefix}_{version}.csv"
            total = check(path, size, count, version == "before")
            print(f"PASS  {path.name} · {total} запросов · PTS, ID кадра и перерисовка")


if __name__ == "__main__":
    test_archives()
