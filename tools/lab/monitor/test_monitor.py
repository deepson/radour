#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Генерация локальных клипов и проверка декодера без GTK и аудиосервера."""

import os
from pathlib import Path
import shlex
import subprocess
import tempfile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
PACKAGES = ["libavformat >= 62", "libavcodec >= 62", "libavutil >= 60",
            "libswscale >= 9", "libass >= 0.17", "glibmm-2.4"]

ASS = r"""[Script Info]
ScriptType: v4.00+
PlayResX: 640
PlayResY: 360
[V4+ Styles]
Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding
Style: Default,DejaVu Sans,42,&H0000FFFF,&H00FFFFFF,&H00000000,&H80000000,0,0,0,0,100,100,0,0,1,2,1,2,48,48,34,1
[Events]
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
Dialogue: 0,0:00:00.10,0:00:00.75,Default,Анна,0,0,0,,{\pos(320,125)}МОНИТОР
"""
SRT = """1
00:00:00,100 --> 00:00:00,750
Первая строка
Вторая строка
"""


def generate(tmp):
    def ffmpeg(*args, data=None):
        subprocess.run(["ffmpeg", "-v", "error", "-nostdin", "-filter_threads", "1",
                        *args], input=data, cwd=tmp, check=True, timeout=60)

    (tmp / "text.ass").write_text(ASS, encoding="utf-8")
    (tmp / "text.srt").write_text(SRT, encoding="utf-8")
    (tmp / "utf16.srt").write_text(SRT, encoding="utf-16")
    (tmp / "list.ffconcat").write_text("ffconcat version 1.0\nfile raw.avi\n")
    (tmp / "list.m3u8").write_text(
        "#EXTM3U\n#EXT-X-TARGETDURATION:9\n#EXTINF:9,\nraw.avi\n#EXT-X-ENDLIST\n")

    # Каждая заливка кодирует номер кадра в красном канале.
    rgb = b"".join(bytes((2 * i, 100, 30)) * (160 * 90) for i in range(90))
    ffmpeg("-f", "rawvideo", "-pix_fmt", "rgb24", "-s", "160x90", "-r", "10",
           "-i", "pipe:0", "-c:v", "rawvideo", "-pix_fmt", "bgr24", "raw.avi", data=rgb)
    h264 = ["-c:v", "libx264", "-threads", "1", "-pix_fmt", "yuv420p",
            "-g", "24", "-bf", "3", "-crf", "14"]
    ffmpeg("-i", "raw.avi", *h264, "fixed.mp4")
    # У кадров 0–39 шаг 100 мс, с кадра 40 шаг составляет 200 мс.
    ffmpeg("-i", "raw.avi", "-vf", r"setpts=if(lt(N\,40)\,N\,40+2*(N-40))",
           "-fps_mode", "vfr", *h264, "variable.mkv")
    # При ненулевом начале потока первый кадр занимает [0, 3.1) с времени ролика.
    ffmpeg("-i", "raw.avi", "-vf", r"setpts=N+30*gt(N\,0)", "-frames:v", "16",
           "-fps_mode", "vfr", *h264, "-output_ts_offset", "5", "held.mkv")
    ffmpeg("-i", "fixed.mp4", "-i", "text.ass", "-i", "text.srt", "-map", "0:v",
           "-map", "1:s", "-map", "2:s", "-c", "copy", "tracks.mkv")
    ffmpeg("-i", "fixed.mp4", "-i", "text.srt", "-c:v", "copy", "-c:s", "mov_text", "tracks.mp4")


def main():
    target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "rust-daw/target"))
    archive = target.resolve() / "release/libdaw_cues.a"
    if not archive.is_file():
        raise SystemExit(f"Отсутствует {archive}. Сначала соберите daw-cues в режиме release.")
    flags = subprocess.check_output(["pkg-config", "--cflags", "--libs", *PACKAGES], text=True)
    with tempfile.TemporaryDirectory(prefix="lab-monitor-") as directory:
        tmp = Path(directory)
        binary = tmp / "test_monitor"
        subprocess.run([*shlex.split(os.environ.get("CXX", "c++")), "-std=c++17", "-O2",
                        "-Wall", "-Wextra", "-I", ROOT / "gtk2_ardour", HERE / "test_monitor.cc",
                        archive, *shlex.split(flags), "-pthread", "-ldl", "-o", binary], check=True)
        generate(tmp)
        subprocess.run([binary, tmp], cwd=tmp, check=True, timeout=90)


if __name__ == "__main__":
    main()
