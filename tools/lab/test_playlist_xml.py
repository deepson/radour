#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Сохранение активного плейлиста и точных событий фейдов в Ardour 9.

python3 -B tools/lab/test_playlist_xml.py --reference

Без --reference проверяются заданные точки и повторное сохранение DAW Lab.
С --reference дополнительно сравниваются оба сохранения с обычным Ardour.
Нужны Linux, bubblewrap и установленные CLI. Только синтетическая сессия,
новый профиль на каждый процесс, Dummy, без сети, X11 и аудиоустройств.
"""
import argparse
import math
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET

HERE = Path(__file__).resolve().parent
sys.dont_write_bytecode = True
sys.path.insert(0, str(HERE / "perf"))
import bench_stop
import test_pcm

FADES = ("FadeIn", "InverseFadeIn", "FadeOut", "InverseFadeOut")
CASES = ("default", "default", "short", "curve", "curve", "level", "time",
         "curve", "64", "64", "65", "65", "default", "default")


def points(case, fade, ticks):
    # Neighbours with the same number of events can differ at just one point.
    count = {"short": 2, "64": 64, "65": 65}.get(case, 5)
    rising = fade in ("FadeIn", "InverseFadeOut")
    step = (13 if fade.endswith("In") else 17) * (7 if count <= 5 else 1)
    for i in range(count):
        sample = i * step + (case == "time" and i == 2)
        value = (i / (count - 1)) ** 2
        if not rising:
            value = 1 - value
        if case == "level" and i == 2:
            value = math.nextafter(value, 1)
        yield f"a{sample * ticks}", value


def fixture(seed, session):
    bench_stop.make_fixture(seed, session, len(CASES))
    path = session / "Base.ardour"
    xml = ET.parse(path)
    ticks = int(xml.find("TempoMap").get("superclocks-per-second")) // test_pcm.RATE
    counter = int(xml.getroot().get("id-counter"))
    for i, (clip, case) in enumerate(zip(xml.findall("Playlists/Playlist/Region"), CASES, strict=True)):
        clip.set("scale-amplitude", ("1", "0.5", "1.25", "0.875")[i % 4])
        clip.set("fade-in-active", str(i % 2))
        clip.set("fade-out-active", str((i // 2) % 2))
        if case == "default":
            continue  # Let Ardour instantiate the normal four curves.
        for fade in FADES:
            counter += 1
            attrs = {"automation-id": "fadein" if fade.endswith("In") else "fadeout",
                     "interpolation-style": "Curved", "time-domain": "AudioTime", "state": "Off"}
            automation = ET.SubElement(ET.SubElement(clip, fade), "AutomationList", attrs, id=str(counter))
            ET.SubElement(automation, "events").text = "".join(
                f"{time} {level:.17g}\n" for time, level in points(case, fade, ticks))
    xml.getroot().set("id-counter", str(counter))
    xml.write(path, encoding="utf-8", xml_declaration=True)
    return active(path)


def active(path):
    xml = ET.parse(path)
    track, = xml.findall(test_pcm.TRACK)
    pid = track.attrib["audio-playlist"]
    playlist, = xml.findall(f"Playlists/Playlist[@id='{pid}'][@type='audio']")
    if len(playlist.findall("Region")) != len(CASES):
        raise ValueError(f"{path}: wrong active playlist size")
    return playlist


def check(playlist, original, label):
    total = 0
    for before, after in zip(original.findall("Region"), playlist.findall("Region"), strict=True):
        name = before.attrib["name"]
        for key in ("id", "name", "start", "length", "source-0", "source-1",
                    "fade-in-active", "fade-out-active", "scale-amplitude"):
            if after.get(key) != before.get(key):
                raise ValueError(f"{label} {name} {key}: {before.get(key)} -> {after.get(key)}")
        for fade in FADES:
            xpath = f"{fade}/AutomationList/events"
            event, = after.findall(xpath)
            rows = event.text.splitlines()
            total += len(rows)
            expected = before.findtext(xpath)
            if expected is not None and event.text != expected:
                raise ValueError(f"{label} {name} {fade}: altered events\n{expected!r}\n{event.text!r}")
            if len(rows) < 2:
                raise ValueError(f"{label} {name} {fade}: missing events")
    return total


def compare(first, other, label):
    # Parse XML to ignore attribute order and indentation. Compare every text
    # value (including the trailing newline of events), ID and child in order.
    def walk(a, b, where):
        if a.tag != b.tag or a.attrib != b.attrib or len(a) != len(b):
            raise ValueError(f"{label} {where}: {a.tag} {a.attrib} [{len(a)}] != "
                             f"{b.tag} {b.attrib} [{len(b)}]")
        if a.text != b.text and (a.tag == "events" or (a.text or "").strip() or (b.text or "").strip()):
            raise ValueError(f"{label} {where}: {a.text!r} != {b.text!r}")
        if (a.tail or "").strip() or (b.tail or "").strip():
            raise ValueError(f"{label} {where}: unexpected text after element")
        for x, y in zip(a, b):
            walk(x, y, f"{where}/{x.tag}[{x.get('name', x.get('id', ''))}]")
    walk(first, other, "Playlist")


def run(studio, reference=None):
    with tempfile.TemporaryDirectory(prefix="playlist-", dir="/tmp") as tmp:
        work = Path(tmp)
        seed = test_pcm.seed_session(work, studio, test_pcm.reference_audio()["24"])
        source = work / "fixture/Base"
        original = fixture(seed, source)
        script = work / "save.lua"
        script.write_text("""
assert(load_session(arg[1], 'Base'))
assert(Session:route_by_name('Anna'):to_track():playlist():n_regions() == tonumber(arg[2]))
assert(Session:save_state('') == 0)
close_session()
print('PLAYLIST_SAVED')
""")
        tools = {"DAWLab": studio / "ardour9-lua"}
        if reference:
            tools["Ardour"] = reference
        saved = {}
        for name, tool in tools.items():
            session = work / name / "Base"
            shutil.copytree(source, session)
            for turn in (1, 2):
                label = f"{name}-{turn}"
                path = session / "Base.ardour"
                previous = path.stat().st_ino
                log = test_pcm.run(work / label, tool, script, session, str(len(CASES)))
                if ("PLAYLIST_SAVED" not in log.splitlines() or "[ERROR]" in log or
                        path.stat().st_ino == previous):
                    raise RuntimeError(f"{label}: save failed\n{log}")
                playlist = active(path)
                events = check(playlist, original, label)
                if turn == 2:
                    compare(saved[name, 1], playlist, label)
                if name == "Ardour":
                    compare(saved["DAWLab", turn], playlist, label)
                saved[name, turn] = playlist
                print(f"{label} · {len(CASES)} регионов · {events} точек фейдов", flush=True)
        print("PASS  XML активного плейлиста совпал, включая все прямые и обратные фейды")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--studio-bin", type=Path, default=test_pcm.STUDIO_BIN)
    parser.add_argument("--reference", type=Path, nargs="?", const=Path("/usr/bin/ardour9-lua"),
                        help="Сравнить с указанным ardour9-lua, по умолчанию /usr/bin/ardour9-lua")
    args = parser.parse_args()
    studio = args.studio_bin.resolve(strict=True)
    reference = args.reference.resolve(strict=True) if args.reference else None
    prefixes = {studio.parent}
    if reference:
        if reference.samefile(studio / "ardour9-lua"):
            parser.error("Нужен независимый эталонный ardour9-lua")
        prefixes.add(reference.parent.parent)
    cmd = ["bwrap", "--die-with-parent", "--unshare-net", "--unshare-pid", "--clearenv"]
    for prefix in prefixes:
        if not (prefix / "lib/ardour9/backends/libdummy_audiobackend.so").is_file():
            parser.error(f"Нет Dummy в {prefix}/lib/ardour9/backends")
    for folder in ("/usr", "/etc", "/bin", "/lib", "/lib64", HERE, *sorted(prefixes - {Path("/usr")})):
        if Path(folder).is_dir():
            cmd += ["--ro-bind", folder, folder]
    cmd += ["--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp", "--tmpfs", "/run"]
    for prefix in prefixes:
        backends = prefix / "lib/ardour9/backends"
        dummy = backends / "libdummy_audiobackend.so"
        cmd += ["--tmpfs", backends, "--ro-bind", dummy, dummy]
    cmd += ["--chdir", HERE, "--setenv", "HOME", "/tmp", "--setenv", "LC_ALL", "C",
            "--setenv", "PATH", "/usr/bin:/bin", "--", "/usr/bin/python3", "-B", "-c",
            "from test_playlist_xml import run, Path, sys; run(*map(Path, sys.argv[1:]))", studio]
    if reference:
        cmd.append(reference)
    subprocess.run(cmd, check=True, timeout=600)


if __name__ == "__main__":
    main()
