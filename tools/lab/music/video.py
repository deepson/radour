#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Publish a closed GPUI montage with its real Ardour master and switchable dialogue."""
import argparse
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess as sp
import tempfile
import xml.etree.ElementTree as ET

from render import export


def clock(ms):
    minutes, rest = divmod(ms, 60000)
    hours, minutes = divmod(minutes, 60)
    return f"{hours:02}:{minutes:02}:{rest//1000:02},{rest%1000:03}"


def subtitles(rows):
    # MP4 has one text sample at a time. Preserve simultaneous dialogue by
    # splitting the display at every line start/end, including true gaps.
    events = {}
    for i, row in enumerate(rows):
        a, b = row["start_ms"], row["end_ms"]
        if a < b:
            events.setdefault(a, []).append((i, row["text"]))
            events.setdefault(b, []).append((i, None))
    active = {}
    last = 0
    count = 0
    for at in sorted(events):
        if active:
            count += 1
            text = "\n".join(active.values())
            yield f"{count}\n{clock(last)} --> {clock(at)}\n{text}\n\n"
        for key, value in events[at]:
            if value is None:
                active.pop(key)
            else:
                active[key] = value
        last = at


def film(gpui, studio, session, target):
    if target.suffix.lower() != ".mp4" or os.path.lexists(target):
        raise ValueError("Укажите новое имя MP4")
    if (session.suffix != ".ardour" or session.is_symlink() or not session.is_file()
            or not (session.parent/".dawlab-copy-v1").is_file()):
        raise ValueError("Нужна закрытая рабочая копия .ardour")
    with tempfile.TemporaryDirectory(dir=target.parent) as stage:
        work = Path(stage)
        if work.is_relative_to(session.parent):
            raise ValueError("Сохраните видео вне каталога сессии")
        master, video, text = (work/n for n in ("mix.wav", "video.mp4", "titles.srt"))
        fd = os.open(session.parent, os.O_RDONLY | os.O_DIRECTORY)
        try:
            fcntl.flock(fd, fcntl.LOCK_SH | fcntl.LOCK_NB)
            root = ET.parse(session).getroot()
            link = root.find("Extra/DAWLabFilm")
            if link is None or not re.fullmatch("[a-f0-9]{16}", link.get("key", "")):
                raise ValueError("В сессии нет монтажа DAW Lab")
            doc = session.with_name(f"DAWLab-Video-{link.get('key')}.fcproj")
            if doc.is_symlink() or not doc.is_file():
                raise ValueError("Не найден документ FilmCraft")
            with doc.open("rb") as f:
                if hashlib.file_digest(f, "sha256").hexdigest() != link.get("sha256"):
                    raise ValueError("Документ FilmCraft изменён вне проекта")
            export(gpui/"host", studio, session, master)
            rate = int(root.get("sample-rate"))
            query = [{"op": "conform", "edit": "status", "rate": rate},
                     {"op": "picture", "path": str(video)}]
            proc = sp.run([gpui/"bin/daw-video", doc, "--pipe"], check=True,
                          input="".join(json.dumps(q)+"\n" for q in query), stdout=-1, text=True)
            data = [json.loads(row) for row in proc.stdout.splitlines()]
            if len(data) != 2 or not all(row["ok"] for row in data):
                raise ValueError(next((d["error"] for d in data if not d["ok"]), "Сбой видео"))
            info = data[0]["result"]
            if data[1]["result"]["ticks"] != sum(v["duration_ticks"] for v in info["video"]):
                raise ValueError("Длина видеоряда не совпала с монтажом")
        finally:
            os.close(fd)
        text.write_text("".join(subtitles(info["captions"])), encoding="utf-8")
        args = ["ffmpeg", "-nostdin", "-loglevel", "error", "-i", video, "-i", master]
        titles = text.stat().st_size > 0
        if titles:
            args += ["-i", text]
        args += ["-map", "0:v:0", "-map", "1:a:0", "-c:v", "copy", "-c:a", "aac",
                 "-b:a", "256k", "-af", f"apad,atrim=end_sample={info['end']}"]
        if titles:
            args += ["-map", "2:s:0", "-c:s", "mov_text", "-disposition:s:0", "0"]
        dest = work/"out.mp4"
        sp.run(args + ["-movflags", "+faststart", dest], check=True)
        os.link(dest, target)
        print(target)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(prog="./run.sh --video-export",
                                     description="Закрытая копия GPUI → MP4 с мастер-шиной и субтитрами")
    for name in ("gpui", "studio"):
        parser.add_argument(name, type=Path, help=argparse.SUPPRESS)
    parser.add_argument("session", type=Path, metavar="СЕССИЯ")
    parser.add_argument("target", type=Path, metavar="ВИДЕО")
    opts = parser.parse_args()
    try:
        film(opts.gpui.resolve(), opts.studio.resolve(), opts.session.absolute(), opts.target.absolute())
    except (OSError, ValueError, RuntimeError, sp.SubprocessError, ET.ParseError) as err:
        parser.error(str(err))
