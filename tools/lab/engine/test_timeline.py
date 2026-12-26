# SPDX-License-Identifier: GPL-3.0-or-later
"""Validate GPUI model edits using a stock Ardour export on isolated synthetic media."""
import argparse
import math
import os
import shutil
import wave
from pathlib import Path
import struct
import subprocess
import tempfile
import xml.etree.ElementTree as ET

from test_dummy import hashes
import test_pcm as pcm


def check_take(work, session, host, stock, expected):
    # The input is shorter than the session, but at the placement point it
    # crosses its end by a non-integral number of musical ticks.
    at, length = 16939, 92160
    voice = [round(3000 * math.sin(i * 0.1)) for i in range(length)]
    with wave.open(str(work / "voice.wav"), "wb") as target:
        target.setparams((1, 2, pcm.RATE, length, "NONE", "not compressed"))
        target.writeframes(struct.pack(f"<{length}h", *voice))
    original = hashes(session)
    (work / "native").mkdir()
    subprocess.run(["cargo", "test", "--offline", "--locked", "-j1", "--manifest-path",
                    pcm.ROOT / "rust-daw/Cargo.toml", "-p", "daw-lab", "--bin", "daw-lab",
                    "ardour::tests::native_take_round_trip", "--", "--ignored", "--exact", "--nocapture"],
                   env=dict(os.environ, LAB_TIMELINE_FIXTURE=str(work), LAB_ENGINE=str(host),
                            LAB_TIMELINE_END=str(expected)), check=True)
    assert original == hashes(session)
    take, = (work / "native").glob("*/*/Base")
    session.rename(work / "offline")
    wav = work / "stereo.wav"
    pcm.run(work / "check-stock", stock / "ardour9-export", "-s", "48000", "-b", "float",
            "-o", wav, take, "Base")
    raw = wav.read_bytes()
    offset = raw.index(b"data") + 4
    size, = struct.unpack_from("<I",raw,offset)
    assert size == expected * 8, (size,expected)
    data = struct.unpack_from(f"<{expected * 2}f",raw,offset + 4)
    base = struct.unpack(f"<{pcm.FRAMES * 2}f",pcm.reference_audio()["float"])
    for channel in [0,1]:
        assert data[channel:2*at:2] == tuple(x*2 for x in base[channel:2*at:2])
        # Native default equal-power center pan. Exclude default region fades.
        for i in range(2400, length-2400):
            j = 2*(at+i)+channel
            dry = base[j]*2 if j<len(base) else 0
            assert abs(data[j] - dry - voice[i] / 32768 * 10**(-3/20)) < 1e-6
    print(f"PASS native take: {length} samples at {at}, stock export {expected} frames")


def check(work, studio, stock, host):
    expected = pcm.reference_audio()
    session = pcm.seed_session(work, studio, expected["24"])
    original = pcm.variant(session, "1", True)
    source = session / "Base.ardour"
    source.write_bytes(original)
    before = hashes(session)
    (work / "edits").mkdir()
    subprocess.run(["cargo", "test", "--offline", "--locked", "-j1", "--manifest-path",
                    pcm.ROOT / "rust-daw/Cargo.toml", "-p", "daw-lab", "--bin", "daw-lab",
                    "ardour::tests::native_fixture_round_trip", "--", "--ignored", "--exact"],
                   env=dict(os.environ, LAB_TIMELINE_FIXTURE=str(work)), check=True)
    copy, = (work / "edits").glob("*/Base")
    assert before == hashes(session)
    assert hashes(session / "interchange") == hashes(copy / "interchange")
    xml = ET.parse(copy / "Base.ardour")
    region = xml.find("Playlists/Playlist/Region")
    scale, = struct.unpack("<f", struct.pack("<f", float(region.get("scale-amplitude"))))
    assert abs(scale - 10 ** (-6 / 20)) < 1e-7
    assert region.get("length").endswith("@a2822400")
    assert ET.tostring(xml.find("Extra")) == ET.tostring(ET.parse(source).find("Extra"))
    session.rename(work / "unavailable")
    out = work / "native.wav"
    pcm.run(work / "profile", stock / "ardour9-export", "-s", "48000", "-b", "float",
            "-o", out, copy, "Base")
    data = pcm.payload(out, "float")
    # Channel-interleaved Float32. reference_audio's float case includes a 0.5 fader.
    target = bytes(480 * 8) + b"".join(struct.pack("<f", x * 2 * scale)
                                        for x, in struct.iter_unpack("<f", expected["float"]))
    # The session range is fixed, so the last 480 frames fall outside the export.
    assert data == target[:len(data)]
    if host:
        # Keep the test explicit about the two session time domains. At
        # 120 bpm, the musical range is rounded out to the next tick.
        for domain, end in [("AudioTime", 109099), ("BeatTime", 109100)]:
            root = work / domain
            root.mkdir()
            base = root / "Base"
            shutil.copytree(work / "unavailable",base)
            snapshot = base / "Base.ardour"
            xml = ET.parse(snapshot)
            xml.find('Config/Option[@name="default-time-domain"]').set("value",domain)
            xml.write(snapshot,encoding="utf-8",xml_declaration=True)
            check_take(root,base,host,stock,end)
    print(f"PASS {pcm.FRAMES} stereo frames Float32, +480 samples, -6 dB, original unavailable")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--studio-bin", type=Path, default=pcm.STUDIO_BIN)
    parser.add_argument("--reference-bin", type=Path, default=Path("/usr/bin"))
    parser.add_argument("--host", type=Path, help="Also test native take import, save and reopen")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as temp:
        check(Path(temp), args.studio_bin.resolve(), args.reference_bin.resolve(), args.host.resolve() if args.host else None)
