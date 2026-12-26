#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Import explicit ASS/SRT, remove the temporary source, reopen and inspect a real save."""
import argparse
from pathlib import Path
import resource
import runpy
import tempfile
import xml.etree.ElementTree as ET

HERE = Path(__file__).resolve().parent
gen = runpy.run_path(str(HERE / "generate.py"))
require = gen["require"]
SRT = """1
00:00:00,125 --> 00:00:02,350
<v Мария.1>Первая строка
вторая строка</v>

2
00:00:01,925 --> 00:00:02,500
Лев: Отвечаю!

3
00:00:04,000 --> 00:00:05,000
МарияХ1: Только в журнале проекта.
"""


def exercise(box, root, filename, raw, roles, modes, lead, head, indices):
    source = root / filename
    source.write_bytes(raw)
    out = root / (filename + " проект")
    project = gen["generate"](box, out, subtitles=source, roles=roles, modes=modes, lead_ms=lead)
    require(source.read_bytes() == raw, "source changed")
    require([p for p in out.rglob("*") if p.is_file()] == [project], "unexpected sidecar")
    before = project.read_bytes()
    source.unlink()  # only this test's own disposable copy, never the tracked ASS
    gen["run"](box, out, "resave")
    require(not source.exists() and project.read_bytes() == before, "source dependency or rewrite")
    data = (project.parent / "Checked.ardour").read_bytes()
    gen["verify_xml"](data)
    recovered, settings, report = gen["inspect_subtitles"](box, data)
    require(recovered == raw, "changed subtitle payload")
    counts = [len(ids) for ids in indices]
    require(report == {"total": len(head), "counts": counts, "head": head, "indices": indices},
            str(report))
    xml = ET.fromstring(data)
    node = xml.find("Extra/DAWLabSubtitles")
    require(node.attrib["source"] == str(source), "unexpected source")
    require(node.attrib["document-id"] == node.attrib["revision"] != "", "revision")
    require(len(node.findall("Chunk")) == 1 + (len(raw) - 1) // (192 * 1024), "chunking")
    require(settings[0]["pattern"] == "" and settings[0]["visible"] == "0", "project scope")
    for item in settings:
        require(item["lead-ms"] == str(lead) and item["offset-ms"] == "0" and item["match"] == "0",
                "wrong lead, offset or match")
    for actor, mode, item in zip(("Ника", "Ян"), modes, settings[1:]):
        route = xml.find(f"Routes/Route[@name='{actor}']")
        require(item["id"] == route.get("id"), "wrong track")
        expected = {"region": ("1", "0"), "placeholder": ("1", "1"), "hidden": ("0", "0")}[mode]
        require((item["visible"], item["lane"]) == expected, "wrong display mode")
    print(f"PASS: {filename}, {len(head)} cues, {counts}, {lead} ms, {modes}, source absent")


def reject(box, root, label, **options):
    out = root / label
    try:
        gen["generate"](box, out, **options)
    except (OSError, RuntimeError) as error:
        require(not out.exists(), "failed import created output")
        print(f"REJECT {label}: {error}")
        return
    raise RuntimeError(f"accepted invalid fixture: {label}")


def check(box, root):
    ass = (HERE / "two_roles.ass").read_bytes()
    exercise(box, root, "Роли & тест.ass", ass, ("Ника", "Ян"), ("region", "placeholder"), 1750,
             [[1000, 3400, "Ника", "Раз, два.\nПроверка связи."],
              [2750, 4000, "Ян", "Слышу тебя."],
              [6200, 7500, "Ника", "Вместе?"], [6200, 8000, "Ян", "Вместе!"]], [[0, 2], [1, 3]])

    # Split the UTF-16LE source across two chunks. A dot in a role must stay
    # literal even when another label would match an unescaped expression.
    srt = b"\xff\xfe" + (SRT.replace("\n", "\r\n") + "\r\n" * 50000).encode("utf-16le")
    exercise(box, root, "Две роли.srt", srt, ("мария.1", "Лев"), ("hidden", "region"), 0,
             [[125, 2350, "Мария.1", "Первая строка\nвторая строка"],
              [1925, 2500, "Лев", "Лев: Отвечаю!"],
              [4000, 5000, "МарияХ1", "МарияХ1: Только в журнале проекта."]], [[0], [1]])

    src = root / "explicit.ass"
    src.write_bytes(ass)
    alias = root / "alias.ass"
    alias.symlink_to(src)
    reject(box, root, "no-file", roles=("Ника", "Ян"))
    reject(box, root, "symlink", subtitles=alias)
    reject(box, root, "missing", subtitles=root / "missing.ass")
    reject(box, root, "lead-low", subtitles=src, lead_ms=-1)
    reject(box, root, "lead-high", subtitles=src, lead_ms=30001)
    reject(box, root, "role-absent", subtitles=src, roles=("Ника", "Анна"))
    reject(box, root, "duplicate", subtitles=src, roles=("ЯН", "Ян"))
    src.write_bytes(ass + b"Dialogue: invalid\n")
    reject(box, root, "partial", subtitles=src)
    unnamed = root / "no-speaker.srt"
    unnamed.write_text("1\n00:00:00,000 --> 00:00:02,000\nБез имени.\n", encoding="utf-8")
    reject(box, root, "unlabelled", subtitles=unnamed)
    src.write_bytes(b"\x00")
    reject(box, root, "broken", subtitles=src)
    src.write_bytes(b"")
    reject(box, root, "empty", subtitles=src)
    with src.open("wb") as stream:
        stream.truncate(32 * 1024 * 1024 + 1)
    reject(box, root, "oversize", subtitles=src)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--box", required=True, type=Path)
    args = parser.parse_args()
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    with tempfile.TemporaryDirectory(prefix="dub-subtitles-", dir="/tmp") as tmp:
        check(args.box.resolve(strict=True), Path(tmp))
