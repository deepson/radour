#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""VIDEO-03/04. Run with the path to daw-video. Requires FFmpeg with libx264."""

from bisect import bisect_right
from contextlib import contextmanager
import json
from pathlib import Path
import subprocess as sp
import sys
import tempfile


def ffmpeg(*args):
    return sp.check_output(["ffmpeg", "-nostdin", "-v", "error", "-filter_threads", "1",
                            "-threads", "1", *args])


def decode(path):
    return ffmpeg("-i", path, "-map", "0:v:0", "-vf", "scale=1:1", "-fps_mode",
                  "passthrough", "-f", "rawvideo", "-pix_fmt", "gray", "-")


def source(path, count, invert):
    # Units of 1001/120000 s. Omit the fourth picture, so its predecessor
    # stays for two NTSC frames. The last picture lasts just a quarter frame.
    value = "208-24*N" if invert else "32+24*N"
    stop = (count - 1) * 4 + 1
    ffmpeg("-f", "lavfi", "-i", "color=black:s=64x48:r=120000/1001",
           "-f", "lavfi", "-i", f"sine=f={800 if invert else 500}:r=48000:d={stop * 1001 / 120000}",
           "-vf", f"trim=end_frame={stop},select='not(mod(n,4))*not(eq(n,12))',"
                  f"geq=lum='{value}':cb=128:cr=128",
           "-fps_mode", "passthrough", "-c:v", "libx264", "-threads", "1", "-pix_fmt", "yuv420p",
           "-video_track_timescale", "120000", "-movie_timescale", "120000",
           "-g", "3", "-bf", "0", "-crf", "10", "-c:a", "pcm_s16le", path)
    probe = json.loads(sp.check_output([
        "ffprobe", "-v", "error", "-select_streams", "v:0", "-show_entries",
        "stream=time_base:packet=pts,duration", "-of", "json", path]))
    assert probe["streams"][0]["time_base"] == "1/120000", probe
    pts = [p["pts"] for p in probe["packets"]]
    assert pts == [i * 4004 for i in range(count) if i != 3], probe
    assert probe["packets"][-1]["duration"] == 1001, probe
    shades = decode(path)
    assert len(shades) == len(pts) and min(abs(a-b) for a, b in zip(shades, shades[1:])) > 20, shades
    return [shades[bisect_right(pts, i * 4004) - 1] for i in range(count)]


def edge(i):
    return (i * 8008 + 2) // 5


@contextmanager
def pipe(binary, path, mode="--pipe"):
    with sp.Popen([binary, path, mode], stdin=sp.PIPE, stdout=sp.PIPE) as proc:
        def call(op, reject=False, **params):
            proc.stdin.write((json.dumps(dict(op=op, rate=48000, **params)) + "\n").encode())
            proc.stdin.flush()
            header = json.loads(proc.stdout.readline())
            if reject:
                assert not header["ok"] and header["error"] and not header.get("bytes", 0), header
                return
            assert header["ok"], header
            data = proc.stdout.read(header["bytes"])
            assert len(data) == header["bytes"]
            return header["result"], data

        try:
            yield call
        finally:
            proc.stdin.close()
            assert proc.wait(timeout=10) == 0


def picture(call, sample, expected):
    info, raw = call("frame", frame=sample, width=64)
    assert len(raw) == info["bytes"] == 64 * 48 * 4
    assert raw[3] == 255 and abs(raw[0] - expected) <= 8, (sample, raw[:4], expected)


def pcm_cut(call, first, second, staged, cut):
    # Recreate the stereo float sources the client hands off to Ardour.
    # The host map slices them at absolute sample addresses, with one
    # spare sample for rounding at a different timeline position.
    sources = {}
    for clip, path in zip(staged["audio"], (second, first), strict=True):
        length = clip["end"] - clip["start"]
        sources[clip["source"]] = ffmpeg(
            "-copyts", "-start_at_zero", "-i", path, "-map", "0:a:0", "-ac", "2",
            "-af", f"aresample=48000:first_pts=0,apad,atrim=end_sample={length+1}",
            "-f", "f32le", "-")

    def render(data):
        result = bytearray()
        for clip in data["audio"]:
            assert len(result) == clip["start"] * 8
            start = clip["offset"]
            stop = start + clip["end"] - clip["start"]
            result += sources[clip["source"]][start * 8:stop * 8]
        assert len(result) == data["end"] * 8
        return result

    split, _ = call("conform", edit="split", frame=edge(cut))
    assert split["audio"][2]["offset"] == edge(cut) - staged["audio"][1]["start"]
    assert render(split) == render(staged)
    undo, _ = call("conform", edit="undo")
    assert undo["audio"] == staged["audio"]


def speed_changes(binary, first, a):
    # Standalone FilmCraft can retime. Linked PCM only maps 1:1.
    with pipe(binary, first, "--batch") as call:
        info, _ = call("info")
        clip = info["video"][0]["id"]
        for speed in [200, 50]:
            call("execute", id="clip.speedDuration", params=dict(clips=[clip], speed=speed))
            for i in reversed(range((len(a) * 100 + speed - 1) // speed)):
                picture(call, edge(i), a[i * speed // 100])
            call("conform", edit="split", frame=edge(1), reject=True)
            call("undo")
            picture(call, edge(1), a[1])


def montage(binary, root):
    first, second = root / "a.mov", root / "b.mov"
    output, project = root / "output.mp4", root / "trim.fcproj"
    a, b = source(first, 7, False), source(second, 9, True)
    expected = b + a
    with pipe(binary, first) as call:
        initial, _ = call("conform", edit="init", captions=[dict(text="А", start_ms=200, end_ms=208)],
                          append=[dict(path=str(second), captions=[dict(text="Б", start_ms=267, end_ms=275)])])
        assert initial["frame_ticks"] == 8475667200
        assert initial["end"] == edge(len(expected)), initial
        assert initial["video"][1]["start"] == initial["audio"][1]["start"] == edge(len(a))
        assert initial["captions"] == [
            dict(text="А", actor="", start_ms=200, end_ms=208),
            dict(text="Б", actor="", start_ms=501, end_ms=509)]
        # No bytes, file, history change or confirmable edit on invalid input.
        for op, frame in [("frame", -1), ("frame", 2**64 - 1), ("split", 2**39), ("trim", 2**39)]:
            call(op, frame=frame, reject=True)
        for params in [dict(append={}), dict(captions=[dict(start_ms=1, end_ms=2**63 - 1, text="X")])]:
            call("conform", edit="init", stage=True, path=str(project), reject=True, **params)
            call("confirm", reject=True)
            assert not project.exists()
            assert call("conform", edit="status")[0] == initial
            picture(call, 0, a[0])
        # The decoder must still use the published cut until confirmation.
        staged, _ = call("conform", edit="left", frame=edge(len(a)), stage=True)
        assert staged["captions"][0]["text"] == "Б"
        assert staged["audio"][1]["start"] == staged["video"][1]["start"] == edge(len(b))
        picture(call, edge(len(a)), b[0])
        call("confirm")
        for n in range(100):
            i = (n * 9) % len(expected)
            picture(call, edge(i), expected[i])
            picture(call, edge(i + 1) - 1, expected[i])
        _, blank = call("frame", frame=edge(len(expected)), width=64)
        assert blank == bytes(64 * 48 * 4), "expected an empty canvas beyond the film"
        call("picture", path=str(output))
        actual = decode(output)
        assert len(actual) == len(expected), (actual, expected)
        assert all(abs(x-y) <= 8 for x, y in zip(actual, expected)), (actual, expected)

        pcm_cut(call, first, second, staged, len(b) + 2)
        # Existing documents must retain intentional trims on reopen.
        trimmed, _ = call("conform", edit="out", frame=edge(len(b) - 1), path=str(project))
        undo, _ = call("conform", edit="undo")
        redo, _ = call("conform", edit="redo")
        assert trimmed["end"] == edge(len(expected) - 1)
        assert trimmed["video"][1]["duration_ticks"] == staged["video"][1]["duration_ticks"]
    with pipe(binary, project) as call:
        reopened, _ = call("conform", edit="status")
        for key in ["video", "audio", "captions", "end"]:
            assert staged[key] == undo[key]
            assert trimmed[key] == redo[key] == reopened[key]
        picture(call, edge(len(b) - 1), a[0])
    speed_changes(binary, first, a)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as folder:
        montage(sys.argv[1], Path(folder))
    print("PASS 30000/1001 VFR, held frame, partial tails, 100 seeks, 16 exported frames, PCM, trim, reopen, 2x and 0.5x")
