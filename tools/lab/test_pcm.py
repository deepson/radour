# SPDX-License-Identifier: GPL-3.0-or-later
"""Compare native Ardour 9.8 and DAWLab WAV exports against known stereo PCM.

Run python3 tools/lab/test_pcm.py after installing the CLI utilities. Each
export uses a new profile, a copy of the same synthetic session and the dummy
backend. This exercises offline export with no dither, effects, resampling or
GUI. The ASS case checks stored session metadata only.
"""
import argparse
import base64
import hashlib
import math
from pathlib import Path
import shutil
import struct
import subprocess
import tempfile
import wave
import xml.etree.ElementTree as ET


RATE = 48000
FRAMES = 96037  # Include a partial render block.
ROOT = Path(__file__).resolve().parents[2]
STUDIO_BIN = ROOT / "local/Studio/bin"
if not STUDIO_BIN.is_dir():
    STUDIO_BIN = ROOT.parent / "Studio/bin"
TRACK = 'Routes/Route[@name="Anna"]'
ASS = """[Script Info]
ScriptType: v4.00+

[Events]
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
Dialogue: 0,0:00:00.15,0:00:01.80,Default,Anna,0,0,0,,Тест реплики
"""


def run(profile, executable, *args, lv2=None):
    env = {"PATH": "/usr/bin:/bin", "LC_ALL": "C", "LANG": "C", "TZ": "UTC"}
    for key in ("HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_DATA_HOME",
                "XDG_STATE_HOME", "XDG_RUNTIME_DIR", "TMPDIR", "LV2_PATH",
                "LADSPA_PATH", "LXVST_PATH", "VST_PATH", "VST3_PATH"):
        directory = profile / key
        directory.mkdir(mode=0o700, parents=True)
        env[key] = str(directory)
    if Path(executable).name.endswith("-export"):
        # The 9.8 CLI may exit while its MIDNAMLoader is parsing hardware
        # descriptions. These are not used in offline audio comparisons.
        env["ARDOUR_NO_PATCHFILES"] = "1"
    if lv2 is not None:
        env["LV2_PATH"] = str(lv2)
    result = subprocess.run([executable, *args], cwd=profile, env=env, timeout=90,
                            stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    (profile / "log.txt").write_bytes(result.stdout)
    output = result.stdout.decode(errors="replace")
    if result.returncode:
        raise RuntimeError(f"{executable} exited with {result.returncode}\n{output}")
    return output


def reference_audio():
    # Distinct peaks and tones expose channel swaps. Exercise the low bits too.
    values = [
        round(peak * math.sin(math.tau * hz * i / RATE)) + (i * 73 + 19 * channel) % 53 - 26
        for i in range(FRAMES)
        for channel, (peak, hz) in enumerate(((3100000, 431), (2100000, 817)))
    ]
    left, right = values[::2], values[1::2]
    if min(max(left), max(right)) < 2000000 or left == right or not any(x & 1 for x in values):
        raise ValueError("Invalid synthetic stereo stimulus")
    # Track gain is 1.0 in the PCM24 case and 0.5 in both 32-bit cases.
    # Ardour 9.8 SampleFormatConverter<int32_t> caps GDither depth at 24.
    return {
        "24": b"".join(x.to_bytes(3, "little", signed=True) for x in values),
        "float": b"".join(struct.pack("<f", x / (1 << 24)) for x in values),
        "32": b"".join(struct.pack("<i", round(x / 2) * 256) for x in values),
    }


def seed_session(work, studio, pcm):
    session = work / "Base"
    run(work / "create", studio / "dawlab9-new_session", "-m", "2", "-s", str(RATE), session)
    lua = work / "track.lua"
    lua.write_text("""
assert(load_session(arg[1], 'Base'))
local track = Session:new_audio_track(2, 2, ARDOUR.RouteGroup(), 1, 'Anna',
    ARDOUR.PresentationInfo.max_order, ARDOUR.TrackMode.Normal, true):front()
assert(track and Session:save_state('') == 0)
close_session()
""")
    run(work / "track", studio / "ardour9-lua", lua, session)
    audio = session / "interchange/Base/audiofiles/Signal.wav"
    with wave.open(str(audio), "wb") as stream:
        stream.setparams((2, 3, RATE, FRAMES, "NONE", "not compressed"))
        stream.writeframes(pcm)

    # Attach the WAV without the GUI importer. Both utilities receive the same
    # stereo source, one playlist region and the exact sample range [0, FRAMES).
    path = session / "Base.ardour"
    xml = ET.parse(path)
    root = xml.getroot()
    counter = int(root.get("id-counter"))

    def new_id():
        nonlocal counter
        counter += 1
        return str(counter)

    root.set("session-range-is-free", "0")
    for option in ("use-region-fades", "use-transport-fades", "use-monitor-fades"):
        xml.find(f'Config/Option[@name="{option}"]').set("value", "0")
    ticks = int(xml.find("TempoMap").get("superclocks-per-second"))
    end = f"a{FRAMES * ticks // RATE}"
    region = dict(name="Signal", type="audio", channels="2", start="a0",
                  length=f"{end}@a0", opaque="1", muted="0")
    region.update({"fade-in-active": "0", "fade-out-active": "0", "scale-amplitude": "1"})
    for channel in range(2):
        source_id = new_id()
        ET.SubElement(xml.find("Sources"), "Source", name=audio.name, type="audio",
                      channel=str(channel), id=source_id, flags="CanRename", origin="", gain="1")
        region[f"source-{channel}"] = region[f"master-source-{channel}"] = source_id
    ET.SubElement(xml.find("Regions"), "Region", region, id=new_id()).set("whole-file", "1")
    ET.SubElement(xml.find("Playlists/Playlist"), "Region", region, id=new_id()).set("whole-file", "0")
    ET.SubElement(xml.find("Locations"), "Location", id=new_id(), name="session",
                  start="a0", end=end, flags="IsSessionRange", locked="0")
    root.set("id-counter", str(counter))
    xml.write(path, encoding="utf-8", xml_declaration=True)
    return session


def variant(seed, gain, subtitles):
    xml = ET.parse(seed / "Base.ardour")
    track = xml.find(TRACK)
    track.find('Processor[@type="amp"]/Controllable[@name="gaincontrol"]').set("value", gain)
    if subtitles:
        settings = {"lead-ms": "100", "offset-ms": "25", "match": "1",
                    "lane": "1", "visible": "1", "pattern": ""}
        extra = ET.SubElement(xml.getroot(), "Extra")
        dub = ET.SubElement(extra, "DAWLabSubtitles", settings, source="test.ass", version="1")
        ET.SubElement(dub, "Chunk").text = base64.b64encode(ASS.encode()).decode()
        ET.SubElement(dub, "Track", settings, id=track.get("id"))
    return ET.tostring(xml.getroot(), encoding="utf-8", xml_declaration=True)


def payload(path, kind, frames=FRAMES):
    # Float WAV can contain a time-dependent PEAK chunk. Compare only sample
    # bytes after checking RIFF boundaries, encoding, interleaving and length.
    raw = path.read_bytes()
    if struct.unpack_from("<4sI4s", raw) != (b"RIFF", len(raw) - 8, b"WAVE"):
        raise ValueError(f"{path} has an invalid RIFF header")
    chunks = {}
    pos = 12
    while pos < len(raw):
        name, size = struct.unpack_from("<4sI", raw, pos)
        if pos + 8 + size > len(raw) or (name in (b"fmt ", b"data") and name in chunks):
            raise ValueError(f"{path} has a malformed {name!r} chunk")
        chunks[name] = raw[pos + 8:pos + 8 + size]
        pos += 8 + size + size % 2
    tag = 3 if kind == "float" else 1
    width = 3 if kind == "24" else 4
    fmt = struct.unpack_from("<HHIIHH", chunks[b"fmt "])
    if fmt != (tag, 2, RATE, RATE * 2 * width, 2 * width, 8 * width):
        raise ValueError(f"{path} unexpected WAV format {fmt}")
    data = chunks[b"data"]
    if len(data) != frames * 2 * width:
        raise ValueError(f"{path} unexpected sample data length {len(data)}")
    return data


def check(work, stock, studio):
    tools = {"Ardour": stock / "ardour9-export", "DAWLab": studio / "dawlab9-export"}
    for name, tool in tools.items():
        version = run(work / name, tool, "-V").splitlines()[0]
        print(f"{tool} ({version})", flush=True)
    expected = reference_audio()
    seed = seed_session(work, studio, expected["24"])
    # AutoConnect runs asynchronously. Keep the original synthetic snapshot
    # intact and wire the export fixture deterministically before either tool
    # sees it. perf/export_start.py tests the independent connection race.
    from perf.export_start_routes import wire_pcm_master
    original = seed / "Base.ardour"
    xml = ET.parse(original)
    added = wire_pcm_master(xml)
    if added:
        print(f"PCM fixture: declared {added} missing Master endpoints before export", flush=True)
        shutil.copyfile(original, work / "BeforeMaster.ardour")
        xml.write(original, encoding="utf-8", xml_declaration=True)
    print(f"{FRAMES} stereo frames at {RATE} Hz. Two clean runs + one with ASS per exporter.")
    for kind, reference in expected.items():
        gain = "1" if kind == "24" else "0.5"
        plain, ass = (variant(seed, gain, sub) for sub in (False, True))
        for name, tool in tools.items():
            for label, session_xml in (("first", plain), ("repeat", plain), ("ASS", ass)):
                job = work / f"{kind}-{name}-{label}"
                session = job / "Base"
                shutil.copytree(seed, session)
                (session / "Base.ardour").write_bytes(session_xml)
                wav = job / "output.wav"
                run(job / "profile", tool, "-s", str(RATE), "-b", kind, "-o", wav, session, "Base")
                actual = payload(wav, kind)
                if actual != reference:
                    width = len(reference) // (2 * FRAMES)
                    offset = next(i for i, byte in enumerate(actual) if byte != reference[i])
                    frame, channel = divmod(offset // width, 2)
                    sample = slice(offset // width * width, offset // width * width + width)
                    step = 2 * width
                    silence = bytes(step)
                    leading = next((i for i in range(FRAMES)
                                    if actual[i*step:(i+1)*step] != silence), FRAMES)
                    changed = sum(actual[i:i+step] != reference[i:i+step]
                                  for i in range(0, len(actual), step))
                    raise ValueError(f"{job.name} ({tool}) frame {frame}, channel {channel + 1}, "
                                     f"expected {reference[sample].hex()}, got {actual[sample].hex()}, "
                                     f"{leading} silent leading frames, {changed}/{FRAMES} different frames, "
                                     f"audio SHA-256 {hashlib.sha256(actual).hexdigest()}")
        digest = hashlib.sha256(reference).hexdigest()
        print(f"PASS -b {kind} gain {gain}, 6 exact renders, audio SHA-256 {digest}", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--reference-bin", type=Path, default=Path("/usr/bin"))
    parser.add_argument("--studio-bin", type=Path, default=STUDIO_BIN)
    parser.add_argument("--keep-under", type=Path, help="retain logs and synthetic sessions under this directory")
    args = parser.parse_args()
    if args.keep_under:
        args.keep_under.mkdir(parents=True, exist_ok=True)
        work = Path(tempfile.mkdtemp(prefix="pcm-", dir=args.keep_under.resolve()))
        print(f"Retaining test data in {work}", flush=True)
        check(work, args.reference_bin.resolve(), args.studio_bin.resolve())
    else:
        with tempfile.TemporaryDirectory(prefix="pcm-") as tmp:
            check(Path(tmp), args.reference_bin.resolve(), args.studio_bin.resolve())
