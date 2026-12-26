#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Собирает настоящий модуль монитора без GTK и проверяет его на синтетике."""

import os
from pathlib import Path
import shlex
import subprocess
import tempfile

from test_monitor import HERE, ROOT, PACKAGES, generate


def clips(tmp):
    generate(tmp)
    subprocess.run(["ffmpeg", "-v", "error", "-nostdin", "-i", "tracks.mkv",
                    "-map", "0", "-c", "copy", "-output_ts_offset", "5", "shifted.mkv"],
                   cwd=tmp, check=True, timeout=30)
    # The first seven vertical stripes encode a unique frame ID, LSB first.
    raw = b"".join(b"".join(bytes([235 if i & (1 << bit) else 16]) * 20
                            for bit in range(8)) * 90 for i in range(90))
    for name, filters in [("cfr", "null"), ("vfr", r"setpts=if(lt(N\,40)\,N\,40+2*(N-40))")]:
        subprocess.run(["ffmpeg", "-v", "error", "-nostdin", "-filter_threads", "1",
                        "-f", "rawvideo", "-pix_fmt", "gray", "-s", "160x90", "-r", "10",
                        "-i", "pipe:0", "-vf", filters, "-fps_mode", "vfr", "-threads", "1",
                        "-g", "50", "-bf", "3", "-c:v", "libx264", "-pix_fmt", "yuv420p",
                        "-output_ts_offset", "5", name + ".mkv"], cwd=tmp,
                       input=raw, check=True, timeout=30)
    subprocess.run(["ffmpeg", "-v", "error", "-nostdin", "-filter_threads", "1",
                    "-f", "rawvideo", "-pix_fmt", "gray", "-s", "160x90", "-r", "24000/1001",
                    "-i", "pipe:0", "-threads", "1", "-c:v", "libx264", "-pix_fmt", "yuv420p",
                    "-video_track_timescale", "24000", "fractional.mp4"],
                   cwd=tmp, input=raw, check=True, timeout=30)
    subprocess.run(["ffmpeg", "-v", "error", "-nostdin", "-filter_threads", "1",
                    "-i", "fixed.mp4", "-vf", "scale=1024:576,setsar=4/3", "-frames:v", "6",
                    "-threads", "1", "-c:v", "libx264", "scaled.mp4"],
                   cwd=tmp, check=True, timeout=30)


def main():
    target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "rust-daw/target"))
    archive = target.resolve() / "release/libdaw_cues.a"
    if not archive.is_file():
        raise SystemExit(f"Сначала соберите {archive} или задайте CARGO_TARGET_DIR.")
    flags = subprocess.check_output(["pkg-config", "--cflags", "--libs", *PACKAGES], text=True)
    with tempfile.TemporaryDirectory(prefix="lab-proxy-") as directory:
        tmp = Path(directory)
        os.environ.update(HOME=directory, XDG_CACHE_HOME=str(tmp / "cache"),
                          XDG_DATA_HOME=directory, XDG_CONFIG_HOME=directory, TMPDIR=directory)
        os.environ.pop("DISPLAY", None)
        os.environ.pop("WAYLAND_DISPLAY", None)
        binary = tmp / "proxy_test"
        subprocess.run([*shlex.split(os.environ.get("CXX", "c++")), "-std=c++17", "-O1",
                        "-Wall", "-Wextra", "-I", ROOT / "gtk2_ardour", HERE / "proxy_test.cc",
                        archive, *shlex.split(flags), "-pthread", "-ldl", "-o", binary],
                       check=True)
        clips(tmp)
        subprocess.run([binary, tmp], cwd=tmp, check=True, timeout=60)


if __name__ == "__main__":
    main()
