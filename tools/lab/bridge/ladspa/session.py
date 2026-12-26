# SPDX-License-Identifier: GPL-3.0-or-later
"""Dummy session round-trip with the D6 compressor. Only a new temporary session."""
import argparse
import hashlib
from pathlib import Path
import re
import shutil
import struct
import sys
import tempfile
import xml.etree.ElementTree as ET

from check import HERE, LAB, ROOT, build
sys.path.insert(0, str(LAB))
import test_export as d6

URI = "urn:dawlab:isolated-peak-compressor"


def f32(x):
    return struct.unpack("<f", struct.pack("<f", x))[0]


def expected(audio):
    # Independent float32 reference. Anchor at 0.5 and Master at 0.5.
    decay = f32(1 - f32(1000 / (48000 * 22.5)))
    peaks = [0., 0.]
    result = bytearray()
    for i, (x,) in enumerate(struct.iter_unpack("<f", audio)):
        c = i % 2
        y = 2 * x  # d6 reference is half the input
        peak = peaks[c] = max(abs(y), f32(peaks[c] * decay))
        if peak > 0.125:
            target = f32(.125 + f32(f32(peak - .125) / 3.5))
            y = f32(y * f32(target / peak))
        result.extend(struct.pack("<f", (y + x) * .5))
    return bytes(result)


def validate(path, work, mode):
    log = d6.run(work, mode, "/case/lua", "/case/session.lua", mode)
    match = re.search(rf"D6 compressor {mode} (\d+) (\d+) 1020 0 2\b", log)
    if not match or f"D6 saved {mode}" not in log:
        raise RuntimeError(log)
    print(match[0], flush=True)
    xml = ET.parse(path)
    processors = xml.findall('Routes/Route/Processor[@type="lv2"]')
    if len(processors) != 1 or processors[0] is not xml.find('Routes/Route[@name="Voice FX"]/Processor[@type="lv2"]'):
        raise RuntimeError("Unexpected plugin on Anchor or another route")
    node = processors[0]
    if (node.get("unique-id"), node.get("active"), node.get("count")) != (URI, "1", "2"):
        raise RuntimeError("Wrong saved plugin or channel count")
    ports = {p.get("symbol"): float(p.get("value")) for p in node.findall("lv2/Port")}
    if ports != dict(threshold=.125, ratio=3.5, release=22.5, freewheel=0., restart=0.):
        raise RuntimeError(f"Bad saved controls {ports}")
    for side in ("Input", "Output"):
        for channel in range(2):
            pins = node.findall(f"{side}Map-{channel}/Channelmap")
            expected_pin = {"type": "audio", "from": "0", "to": str(channel)}
            if len(pins) != 1 or pins[0].attrib != expected_pin:
                raise RuntimeError(f"Bad {side} mapping for channel {channel}")
    if node.findall("ThruMap/Channelmap"):
        raise RuntimeError("Unexpected parallel path around the compressor")
    plugin_id = node.get("id", "")
    directory = node.find("lv2").get("state-dir", "")
    if not re.fullmatch(r"[0-9]+", plugin_id) or not re.fullmatch(r"state[0-9]+", directory):
        raise RuntimeError("Unexpected state directory")
    state = (path.parent / "plugins" / plugin_id / directory / "state.ttl").read_text()
    if f"lv2:appliesTo <{URI}>" not in state or f"<{URI}#peak-v1>" not in state:
        raise RuntimeError("Missing LV2 detector state")
    return match[2]


def test(root, work):
    # Reuse the D6 private runtime and clean session creator. Move its gain
    # fixture completely outside LV2_PATH before any Ardour process starts.
    unused = d6.prepare(root, work, 1)
    unused.rename(work / "unused-gain")
    for pattern in ("lib/libardour.so*", "lib/libardourcp.so*", "lua", "export"):
        for binary in sorted(work.glob(pattern)):
            print(f"{binary.name} SHA-256 {hashlib.sha256(binary.read_bytes()).hexdigest()}", flush=True)
    if any((work / "lv2").iterdir()):
        raise RuntimeError("Preflight requires an empty LV2_PATH")
    print("Preflight: Dummy, empty LV2_PATH, no compressor built", flush=True)
    d6.lua(work, "create", 1)
    audio = d6.reference_audio()
    path, ticks, wav = d6.attach(work, audio["24"])
    original = wav.read_bytes()
    d6.check_state(path, False, 1)
    extent = (0, d6.FRAMES)
    d6.render(work, path, ticks, "baseline", extent, audio["float"])
    # Do not expose the compressor until the empty graph has exported.
    bundle = work / "lv2/voice.lv2"
    with tempfile.TemporaryDirectory(prefix="voice-build-") as tmp:
        build(Path(tmp), bundle)
    shutil.copyfile(HERE / "session.lua", work / "session.lua")
    wet = expected(audio["float"])
    dry = b"".join(struct.pack("<f", x * 1.5) for x, in struct.iter_unpack("<f", audio["float"]))
    if wet in (dry, audio["float"]):
        raise RuntimeError("Trivial stimulus")
    preroll = validate(path, work, "insert")
    d6.render(work, path, ticks, "compression", extent, wet)
    if validate(path, work, "reopen") != preroll:
        raise RuntimeError("Latency changed after save")
    d6.render(work, path, ticks, "reloaded", extent, wet)
    host = bundle / "bridge-host"
    disabled = work / "disabled"
    host.rename(disabled)
    try:
        d6.render(work, path, ticks, "missing-worker", extent, dry)
    finally:
        disabled.rename(host)
    if original != wav.read_bytes():
        raise RuntimeError("Original WAV changed")
    print("PASS 3 controls on both channels, LV2 state, compressed and fallback PCM, unchanged source")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=ROOT, help="source root with a built build/")
    parser.add_argument("--keep-under", type=Path, help="retain the new case under this parent")
    args = parser.parse_args()
    if args.keep_under:
        directory = Path(tempfile.mkdtemp(prefix="d6-voice-", dir=args.keep_under)).resolve()
        print(directory, flush=True)
        test(args.root.resolve(), directory)
    else:
        with tempfile.TemporaryDirectory(prefix="d6-voice-") as directory:
            test(args.root.resolve(), Path(directory).resolve())
