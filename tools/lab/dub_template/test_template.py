#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Test an empty two-actor template and its actual exported audio in a disposable copy."""
import argparse
import math
from pathlib import Path
import resource
import runpy
import shutil
import struct
import tempfile
import wave
import xml.etree.ElementTree as ET

generator = runpy.run_path(str(Path(__file__).with_name("generate.py")))
RATE, FRAMES, PRESET = (generator[k] for k in ("RATE", "FRAMES", "PRESET"))
ACTORS = (("Ника", (431,), 0.25, 1.0), ("Ян", (619,), 2.0, 2.75))
BED = ("M&E", (167, 251), 0, 4)


def require(ok, message):
    if not ok:
        raise RuntimeError(message)


def add_tones(work):
    preset = ET.Element("ExportPreset", id=PRESET, name="DubLab PCM")
    ET.SubElement(preset, "ExportFormat", id="20b4ab09-6452-4cb3-bd66-b921cdbd2942")
    filename = ET.SubElement(preset, "ExportFilename")
    ET.SubElement(filename, "Folder", relative="1", path="export")
    for field in ("label", "session", "snapshot", "timespan", "revision", "time", "date"):
        ET.SubElement(filename, "Field", name=field, enabled="1" if field == "timespan" else "0")
    (work / "preset").mkdir()
    ET.ElementTree(preset).write(work / "preset/test.preset", encoding="utf-8", xml_declaration=True)

    # Inject only media, regions and fade settings. Leave the entire mixer intact.
    session = work / "DubLab"
    path = session / "DubLab.ardour"
    xml = ET.parse(path)
    root = xml.getroot()
    counter = int(root.attrib["id-counter"])

    def new_id():
        nonlocal counter
        counter += 1
        return str(counter)

    for option in ("use-region-fades", "use-transport-fades", "use-monitor-fades"):
        xml.find(f'Config/Option[@name="{option}"]').set("value", "0")
    ticks = int(xml.find("TempoMap").attrib["superclocks-per-second"])
    for index, (name, freqs, start, stop) in enumerate((*ACTORS, BED)):
        channels = len(freqs)
        file = session / f"interchange/DubLab/audiofiles/tone{index}.wav"
        peak = 8192 if channels == 1 else 2048
        values = [round(peak * math.sin(math.tau * hz * i / RATE))
                  if start * RATE <= i < stop * RATE else 0
                  for i in range(FRAMES) for hz in freqs]
        with wave.open(str(file), "wb") as stream:
            stream.setparams((channels, 2, RATE, FRAMES, "NONE", "not compressed"))
            stream.writeframes(struct.pack(f"<{len(values)}h", *values))

        region = dict(name=file.stem, type="audio", channels=str(channels), start="a0",
                      length=f"a{FRAMES * ticks // RATE}@a0", opaque="1", muted="0")
        region.update({"fade-in-active": "0", "fade-out-active": "0", "scale-amplitude": "1"})
        for ch in range(channels):
            source_id = new_id()
            ET.SubElement(xml.find("Sources"), "Source", name=file.name, type="audio",
                          channel=str(ch), id=source_id, flags="CanRename", origin="", gain="1")
            region[f"source-{ch}"] = region[f"master-source-{ch}"] = source_id
        playlist_id = xml.find(f"Routes/Route[@name='{name}']").attrib["audio-playlist"]
        playlist = xml.find(f"Playlists/Playlist[@id='{playlist_id}']")
        ET.SubElement(xml.find("Regions"), "Region", region, id=new_id()).set("whole-file", "1")
        ET.SubElement(playlist, "Region", region, id=new_id()).set("whole-file", "0")
    root.set("id-counter", str(counter))
    xml.write(path, encoding="utf-8", xml_declaration=True)


def samples(work, name):
    file = (work / "exports" / f"{name}.wav").resolve(strict=True)
    require(file.is_relative_to(work), "external export")
    data = file.read_bytes()
    require(struct.unpack_from("<4sI4s", data) == (b"RIFF", len(data) - 8, b"WAVE"), name)
    offset = 12
    chunks = {}
    while offset < len(data):
        tag, size = struct.unpack_from("<4sI", data, offset)
        offset += 8
        require(offset + size <= len(data) and tag not in chunks, f"invalid chunk {tag}")
        chunks[tag] = data[offset:offset + size]
        offset += size + (size & 1)
    fmt = struct.unpack_from("<HHIIHH", chunks[b"fmt "])
    require(fmt == (3, 2, RATE, RATE * 8, 8, 32), f"{name} format {fmt}")
    values = struct.unpack(f"<{FRAMES * 2}f", chunks[b"data"])
    require(all(math.isfinite(x) and abs(x) < 1 for x in values), f"{name} clip/NaN")
    return values


def rms(values, start, end, channel):
    part = values[int(start * RATE) * 2 + channel:int(end * RATE) * 2:2]
    return math.sqrt(sum(x * x for x in part) / len(part))


def analyze(work):
    full, duck, bed, wet, dry = (samples(work, name) for name in ("full", "duck", "bed", "wet", "dry"))
    # Voices at -infinity must leave only ducked M&E. The room must follow the
    # voice fader but the detector must not. Independent exports must sum back.
    residual = max(abs(f - d - w) for f, d, w in zip(full, duck, wet))
    require(residual < 1e-6, f"unexpected path or mix error: {residual}")
    for ch, hz in enumerate(BED[1]):
        expected = (round(2048 * math.sin(math.tau * hz * i / RATE)) / 32768
                    for i in range(FRAMES))
        error = max(abs(x - y) for x, y in zip(expected, bed[ch::2]))
        require(error < 1e-6, f"key off: altered M&E channel {ch}, peak error {error}")

        def reduction(start, stop):
            ratio = rms(duck, start, stop, ch) / rms(bed, start, stop, ch)
            require(ratio > 0, "missing M&E during dialogue")
            return 20 * math.log10(ratio)

        require(abs(reduction(0.05, 0.20)) < 0.01, "duck before dialogue")
        for actor, _, start, stop in ACTORS:
            voice = rms(dry, start + 0.20, stop - 0.05, ch)
            during = reduction(start + 0.25, stop - 0.05)
            recovered = reduction(stop + 0.80, stop + 0.95)
            tail = rms(wet, stop + 0.04, stop + 0.14, ch)
            late = rms(wet, stop + 0.80, stop + 0.95, ch)
            print(f"{actor} {'LR'[ch]}: M&E {during:.3f} dB, recovered {recovered:.3f} dB, "
                  f"room RMS {tail:.6f} -> {late:.6f}")
            require(0.12 < voice < 0.13, f"{actor}: missing or doubled direct voice")
            require(-10 < during < -8 and abs(recovered) < 0.5, f"{actor}: duck/release")
            require(rms(dry, stop + 0.04, stop + 0.14, ch) < 1e-7, "dry tail")
            require(tail > 0.0005 and late < tail * 0.1, f"{actor}: missing room decay")
    print(f"PASS: two actors, post-fader room, pre-fader duck, mix peak error {residual:.3g}")


def reject_bad_graphs(saved):
    for fault in ("post-fader key", "extra output", "armed track"):
        xml = ET.fromstring(saved)
        voices = xml.find("Routes/Route[@name='Голоса']")
        actor = xml.find("Routes/Route[@name='Ян']")
        if fault == "post-fader key":
            key = voices.find("Processor[@type='send']")
            voices.remove(key)
            voices.append(key)
        elif fault == "extra output":
            port = actor.find("IO[@direction='Output']/Port")
            ET.SubElement(port, "Connection", other="Master/audio_in 1")
        else:
            actor.find("Controllable[@name='rec-enable']").set("value", "1")
        try:
            generator["verify_xml"](ET.tostring(xml, encoding="utf-8"))
        except RuntimeError:
            continue
        raise RuntimeError(f"accepted invalid session: {fault}")


def exercise(box, root):
    dest = root / "Тест озвучки"
    dest.mkdir()
    original = generator["generate"](box, dest)
    saved = original.read_bytes()
    require(ET.fromstring(saved).find("Extra/DAWLabSubtitles") is None, "implicit subtitle import")
    reject_bad_graphs(saved)
    require([p for p in dest.rglob("*") if p.is_file()] == [original], "unwanted output")
    alias = root / "alias"
    alias.symlink_to(root / "empty", target_is_directory=True)
    (root / "empty").mkdir()
    for rejected in (dest, alias, box):
        try:
            generator["destination"](box, rejected)
        except RuntimeError:
            pass
        else:
            raise RuntimeError(f"unsafe destination accepted: {rejected}")

    work = root / "scratch"
    shutil.copytree(dest, work)
    run = generator["run"]
    run(box, work, "check")
    add_tones(work)
    for name in ("full", "duck", "bed", "wet", "dry"):
        run(box, work, name)
    require(original.read_bytes() == saved, "modified clean template")
    analyze(work)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--box", required=True, type=Path, help="unpacked DAW Lab Linux directory")
    args = parser.parse_args()
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    with tempfile.TemporaryDirectory(prefix="dub-check-", dir="/tmp") as tmp:
        exercise(args.box.resolve(strict=True), Path(tmp))
