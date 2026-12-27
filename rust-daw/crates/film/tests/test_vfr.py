#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""VIDEO-08. Run with the path to daw-video. Requires FFmpeg with libx264.

Each 64x32 image carries a 16-bit ID. Compare the monitor and every exported
picture to independent presentation-order decoding and integer ffprobe PTS.
The long source is sparse. Only its final seconds are ever exported.
"""
from bisect import bisect_right
from fractions import Fraction
import json
from math import ceil
from pathlib import Path
import random
import subprocess as sp
import sys
import tempfile

from test_timing import pipe

SIZE = 64 * 32
NTSC = Fraction(30000, 1001)
CUSTOM = Fraction(29321, 1000)
SCALE = {NTSC: 254016000000, CUSTOM: 254016003559}
# Alternate early/late pictures, with a hold every 31 pictures.
VFR = "4*N+4*floor(N/31)+2*eq(mod(N,17),6)-2*eq(mod(N,17),12)"


def ffmpeg(*args):
    return sp.check_output(["ffmpeg", "-v", "error", "-nostdin", "-filter_threads", "1",
                            "-threads", "1", *args], timeout=45)


def source(path, count, seed, fps=NTSC, *, offset="0", b=0, step=4, grid=VFR):
    ts = fps.numerator * step
    video = (f"trim=end_frame={count},setpts='{grid}',"
             f"geq=lum='30+180*mod(floor(({seed}+N)/pow(2,floor(X/8)+8*floor(Y/16))),2)':cb=128:cr=128")
    ffmpeg("-f", "lavfi", "-i", f"color=black:s=64x32:r={ts}/{fps.denominator}", "-vf", video,
           "-fps_mode", "passthrough", "-c:v", "libx264", "-threads", "1", "-pix_fmt", "yuv420p",
           "-crf", "10", "-g", "12", "-bf", str(b), "-video_track_timescale", str(ts),
           "-movie_timescale", str(ts), "-output_ts_offset", offset, path)


def custom(path):
    """Test fixture for the client. Split at 5 and 29, then move insert 2 right."""
    source(path, 93, 100, CUSTOM, offset="2.375")


def tag(raw, stride=1):
    return sum((raw[(y*64+x)*stride] > 127) << i
               for i, (y, x) in enumerate((y, x) for y in (8, 24) for x in range(4, 64, 8)))


def probe(path):
    info = json.loads(sp.check_output([
        "ffprobe", "-v", "error", "-threads", "1", "-select_streams", "v:0", "-show_entries",
        "frame=pts,duration:stream=start_pts,time_base", "-of", "json", path], timeout=45))
    stream = info["streams"][0]
    pts = [p["pts"] for p in info["frames"]]
    pixels = ffmpeg("-i", path, "-map", "0:v:0", "-fps_mode", "passthrough",
                    "-threads", "1", "-f", "rawvideo", "-pix_fmt", "gray", "-")
    assert len(pixels) == len(pts) * SIZE
    ids = [tag(pixels[i:i+SIZE]) for i in range(0, len(pixels), SIZE)]
    assert pts == sorted(set(pts)) and pts[0] == stream["start_pts"]
    return Fraction(stream["time_base"]), pts, ids, info["frames"][-1]["duration"]


def reference(path, fps, seed, shifted, speed=100):
    unit, pts, ids, duration = probe(path)
    assert (pts[0] > 0) == shifted
    assert ids == list(range(seed, seed+len(pts)))
    starts = [(p-pts[0]) * unit * fps for p in pts]
    assert len(set(b-a for a, b in zip(starts, starts[1:]))) >= 3
    # The source plays through the final partial program frame, then retimes.
    length = ceil(starts[-1] + duration * unit * fps)

    def at(n):
        return ids[bisect_right(starts, Fraction(n * speed, 100)) - 1]

    return (length*100+speed-1)//speed, at, starts


def sample(n, fps):
    return (n * 48000 * fps.denominator + fps.numerator//2) // fps.numerator


def monitor(call, fps, indices, at):
    for i in indices:
        edge = sample(i, fps)
        for delta in (0, -1, 1):
            if edge + delta < 0:
                continue
            header, raw = call("frame", frame=edge+delta, width=64)
            assert len(raw) == header["bytes"] == SIZE * 4
            if not delta:
                # The still monitor displays only the exact requested tick.
                assert header["ticks"] * fps == i * SCALE[fps]
            expected = at(i-1 if delta == -1 else i)
            assert tag(raw, 4) == expected, (i, delta, tag(raw, 4), expected)


def exported(call, path, fps, expected, op="picture"):
    reply, _ = call(op, path=str(path))
    unit, pts, ids, _ = probe(path)
    assert len(ids) == len(expected), (len(ids), len(expected))
    for i, (p, actual, want) in enumerate(zip(pts, ids, expected)):
        assert p * unit * fps == i, (i, p, unit, fps)
        assert actual == want, (i, actual, want)
    return reply


def custom_cut(binary, root):
    path = root / "irregular.mov"
    custom(path)
    n, at, _ = reference(path, CUSTOM, 100, True)
    assert n == 95
    order = [*range(5), *range(29, n), *range(5, 29)]
    expected = [at(i) for i in order]
    assert expected[71] == 105 and expected[70] == 192
    project = root / "swap.fcproj"
    with pipe(binary, path) as call:
        first, _ = call("conform", edit="status")
        period = first["frame_ticks"]
        assert first["ticks_per_second"] == SCALE[CUSTOM] == period * CUSTOM
        mark = first["video"][0]["media_revision"], 5 * period
        split, _ = call("conform", edit="split", frame=sample(5, CUSTOM))
        assert split["video"][1]["ticks"] == split["video"][1]["in_ticks"] == mark[1]
        call("conform", edit="split", frame=sample(29, CUSTOM))
        moved, _ = call("conform", edit="right", frame=sample(5, CUSTOM), path=str(project))
        row = moved["video"][2]
        assert row["ticks"] == 71 * period and row["duration_ticks"] == 24 * period
        assert (row["media_revision"], row["in_ticks"]) == mark
        monitor(call, CUSTOM, reversed(range(n)), expected.__getitem__)
        result = exported(call, root / "swap.mp4", CUSTOM, expected)
        assert result["ticks"] == sum(c["duration_ticks"] for c in moved["video"])
    with pipe(binary, project) as call:
        opened, _ = call("conform", edit="status")
        assert opened["video"] == moved["video"]
        monitor(call, CUSTOM, [71, 0, 94, 70, 5], expected.__getitem__)


def appended_end(binary, root):
    path = root / "full.mov"
    source(path, 20, 100, CUSTOM, step=1, grid="N")
    with pipe(binary, path) as call:
        data, _ = call("conform", edit="init", append=[dict(path=str(path)) for _ in range(3)])
        assert data["end"] == sample(80, CUSTOM)
        assert call("frame", frame=data["end"], width=64)[1] == bytes(SIZE * 4)
        exported(call, root / "full.mp4", CUSTOM, list(range(100, 120)) * 4)


def shifted_join(binary, root):
    first, next_ = root / "zero.mov", root / "shift.mov"
    source(first, 111, 300)
    source(next_, 100, 600, offset="2.375", b=3)
    a, left, _ = reference(first, NTSC, 300, False)
    b, right, _ = reference(next_, NTSC, 600, True)
    wanted = [right(i) for i in range(b)] + [left(i) for i in range(a)]
    with pipe(binary, first) as call:
        initial, _ = call("conform", edit="init", append=[dict(path=str(next_))])
        assert initial["ticks_per_second"] == SCALE[NTSC]
        assert initial["video"][1]["start"] == sample(a, NTSC)
        call("conform", edit="left", frame=sample(a, NTSC))
        order = list(range(a+b))
        random.Random(8).shuffle(order)
        monitor(call, NTSC, order, wanted.__getitem__)
        exported(call, root / "joined.mp4", NTSC, wanted)
    # Standalone FilmCraft supports retiming, whereas V1 only accepts 1:1 cuts.
    with pipe(binary, next_, "--batch") as call:
        clip = call("info")[0]["video"][0]["id"]
        for speed in [50, 200]:
            call("execute", id="clip.speedDuration", params=dict(clips=[clip], speed=speed))
            length, at, _ = reference(next_, NTSC, 600, True, speed)
            monitor(call, NTSC, reversed(range(length)), at)
            exported(call, root / f"speed{speed}.mp4", NTSC, [at(i) for i in range(length)], "mp4")
            call("undo")


def long_seek(binary, root):
    path = root / "long.mov"
    # Two timestamp gaps, each below signed 32-bit container delta bounds.
    grid = "N+floor(N/31)+2*floor(N/17)+990000*(gte(N,100)+gte(N,200))"
    source(path, 304, 1000, offset="2.375", step=1, grid=grid)
    count, at, starts = reference(path, NTSC, 1000, True)
    assert 18*3600 < count / NTSC < 19*3600
    with pipe(binary, path) as call:
        meta, _ = call("conform", edit="status")
        assert meta["end"] == sample(count, NTSC) > 2**31
        queries = [ceil(t) for t in starts]
        queries.extend(random.Random(8).sample(range(count), 200))
        random.Random(13).shuffle(queries)
        monitor(call, NTSC, queries, at)
        start = count-73
        call("conform", edit="in", frame=sample(start, NTSC))
        tail = [at(i) for i in range(start, count)]
        monitor(call, NTSC, range(len(tail)), tail.__getitem__)
        exported(call, root / "end.mp4", NTSC, tail)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as folder:
        root = Path(folder)
        custom_cut(sys.argv[1], root)
        appended_end(sys.argv[1], root)
        shifted_join(sys.argv[1], root)
        long_seek(sys.argv[1], root)
        size = sum(p.stat().st_size for p in root.iterdir() if p.is_file())
        print(f"PASS VIDEO-08 zero/shifted PTS, 29.321 and 30000/1001 fps, 18h seek, 0.5x and 2x, {size} bytes")
