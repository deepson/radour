# SPDX-License-Identifier: GPL-3.0-or-later
"""Синтетическая сессия bench_stop с отдельным именем WAV на каждый клип.

Один стереофайл даёт два Source и одну область whole-file. По умолчанию
все пути внутри новой копии указывают на один inode, и запись через любое
имя затронет все ссылки этой копии. При independent=True каждый путь
получает отдельный WAV с уникальными отсчётами в обоих каналах.
"""
import copy
import os
from pathlib import Path
import sys
import wave
import xml.etree.ElementTree as ET

# Bind the original function before a probe substitutes bench_stop.make_fixture.
if __package__:
    from .bench_stop import make_fixture as make_shared_fixture
else:
    from bench_stop import make_fixture as make_shared_fixture


def _stem(i):
    return "Signal" if i == 1 else f"Signal-{i:04d}"


def _mark_pcm(pcm, seed_pcm, index):
    # Encode 1..10000 in the low bits of the first 14 frames of each
    # channel. XOR changes a sample by at most one unit, even at full scale.
    low = 0 if sys.byteorder == "little" else 2  # wave exposes samples in native order
    for bit in range(14):
        mask = (index >> bit) & 1
        for offset in (6 * bit + low, 6 * bit + low + 3):
            pcm[offset] = seed_pcm[offset] ^ mask


def _independent_wavs(original, count):
    # test_pcm.seed_session writes plain 48 kHz stereo PCM24. Read the
    # copied file once, before overwriting even its first (Signal.wav) path.
    with wave.open(str(original), "rb") as stream:
        params = stream.getparams()
        if params[:3] != (2, 3, 48000) or params.nframes < 14:
            raise ValueError("Expected 48 kHz stereo PCM24 with at least 14 frames")
        seed_pcm = stream.readframes(params.nframes)
    if len(seed_pcm) != params.nframes * 6:
        raise ValueError("Truncated stereo PCM24 data")

    pcm = bytearray(seed_pcm)
    for i in range(1, count + 1):
        _mark_pcm(pcm, seed_pcm, i)
        path = original.with_name(_stem(i) + ".wav")
        with path.open("wb" if i == 1 else "xb") as file, wave.open(file, "wb") as stream:
            stream.setparams(params)
            stream.writeframes(pcm)


def make_fixture(seed, session, count, independent=False):
    """Use a fresh destination and the Base session from test_pcm.seed_session."""
    seed, session = Path(seed), Path(session)
    if type(count) is not int or not 1 <= count <= 10000:
        raise ValueError("Expected 1–10000 regions")
    if type(independent) is not bool:
        raise ValueError("Expected a boolean independent flag")
    if seed.resolve() in session.resolve().parents:
        raise ValueError("The destination must be outside the seed")
    make_shared_fixture(seed, session, count)
    path = session / "Base.ardour"
    xml = ET.parse(path)
    sources, regions = xml.find("Sources"), xml.find("Regions")
    clips = xml.findall("Playlists/Playlist/Region")
    whole, = regions.findall("Region")
    stereo = sorted(sources.findall("Source"), key=lambda s: s.get("channel"))
    if (len(clips) != count or whole.get("whole-file") != "1" or
            [(s.get("name"), s.get("channel")) for s in stereo] != [("Signal.wav", "0"), ("Signal.wav", "1")]):
        raise ValueError("Expected one stereo Signal.wav in the synthetic seed")

    # Preserve the shared case's clip IDs, names, source offsets and timing.
    audio = Path("interchange/Base/audiofiles/Signal.wav")
    original = session / audio
    if original.samefile(seed / audio):
        raise ValueError("The copied WAV must be independent of the seed")
    if independent:
        _independent_wavs(original, count)
    counter = int(xml.getroot().get("id-counter"))
    for i, clip in enumerate(clips[1:], 2):
        stem = _stem(i)
        wav = original.with_name(stem + ".wav")
        if not independent:
            os.link(original, wav)
        # Without a stereo whole-file region Session::set_state would create
        # two separate mono regions while loading the unrepresented sources.
        parent = copy.deepcopy(whole)
        for channel, template in enumerate(stereo):
            source = copy.deepcopy(template)
            counter += 1
            source.attrib.update(id=str(counter), name=wav.name)
            sources.append(source)
            for region in (parent, clip):
                region.set(f"source-{channel}", str(counter))
                region.set(f"master-source-{channel}", str(counter))
        counter += 1
        parent.attrib.update(id=str(counter), name=stem)
        regions.append(parent)

    xml.getroot().set("id-counter", str(counter))
    xml.write(path, encoding="utf-8", xml_declaration=True)
    verify_fixture(path, count)


def verify_fixture(snapshot, count):
    """Check original clips and their sources, allowing later recorded takes."""
    xml = ET.parse(snapshot)
    track = xml.find("Routes/Route[@name='Anna']")
    playlist = xml.find(f"Playlists/Playlist[@id='{track.get('audio-playlist')}']")
    sources = xml.findall("Sources/Source")
    parents = xml.findall("Regions/Region")
    clips = playlist.findall("Region")
    ids = [int(node.get("id")) for node in sources + parents + clips]
    if len(set(ids)) != len(ids) or max(ids) > int(xml.getroot().get("id-counter")):
        raise ValueError("Duplicate or unallocated IDs")
    by_id = {node.get("id"): node for node in sources}
    by_name = {node.get("name"): node for node in parents + clips}
    for i in range(1, count + 1):
        stem = _stem(i)
        parent, clip = by_name[stem], by_name[f"Signal.{i}"]
        if parent.get("whole-file") != "1" or clip.get("whole-file") != "0":
            raise ValueError(f"Bad whole-file flags for {stem}")
        for channel in ("0", "1"):
            sid = clip.get("source-" + channel)
            source = by_id[sid]
            if (source.get("name") != stem + ".wav" or source.get("channel") != channel or
                    source.get("type") != "audio" or parent.get("source-" + channel) != sid or
                    any(r.get("channels") != "2" or r.get("master-source-" + channel) != sid
                        for r in (parent, clip))):
                raise ValueError(f"Broken source for {stem} channel {channel}")
