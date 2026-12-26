# SPDX-License-Identifier: GPL-3.0-or-later
"""One project through cue, recording, key send, two Windows VSTs and restart."""
from pathlib import Path
import os
import subprocess as sp
import time
import xml.etree.ElementTree as ET


def record(call, channel, key, wait, out, faults):
    assert Path.cwd() == Path("/test") and not Path("/dev/snd").exists()
    assert os.environ["XDG_RUNTIME_DIR"] == "/test/runtime"
    voice = channel("Ника")["id"]
    call("workspace.select", route=voice)
    call("workspace.record_target", route=voice)
    call("transport.auto_play", enabled=False)
    call("cue.lead", ms=250)

    def state():
        return call("session.status")

    def space(shift=False):
        if shift:
            key("Shift_L", 1)
        key("space", 1)
        key("space", 0)
        if shift:
            key("Shift_L", 0)

    origin = 98400  # 2.30 s less 250 ms at 48 kHz
    call("cue.go", index=0)
    wait(lambda: state()["frame"] == origin and not state()["playing"])
    previous = call("session.regions")["value"]
    with sp.Popen(["/test/dry-input"], stdin=sp.PIPE, stdout=sp.PIPE, text=True) as source:
        output = source.stdout.readline().strip()
        assert output == "dry-oracle:signal", output
        try:
            sp.run(["pw-link", output, "synthetic-input:input_MONO"], check=True, timeout=5)
            # Let the source connection and the editors' X11 background work settle.
            time.sleep(1.)
            start_overruns, start_frame = faults.position(source)
            space(True)
            wait(lambda: state()["recording"] and state()["frame"] > 110400)
            time.sleep(.2)
            space()
            wait(lambda: not state()["recording"] and not state()["playing"], 25)
            end_overruns, end_frame = faults.position(source)
            status = state()
            print("JACK frames", end_frame - start_frame, "source XRUN", end_overruns - start_overruns,
                  "take XRUN", status["last_capture_xruns"], "failed", status["failed_takes"], flush=True)
            assert not status["failed_takes"] and end_frame > start_frame
        finally:
            source.stdin.close()
    old_ids = {row["id"] for row in previous}
    fresh, = [r for r in call("session.regions")["value"] if r["id"] not in old_ids]
    assert fresh["track"] == voice and fresh["start"] == origin, fresh
    assert fresh["length"] > 12000
    call("cue.go", index=1)
    wait(lambda: state()["frame"] == 156000 and not state()["playing"])
    call("session.save")
    copies = []
    for path in out.glob("*/Studio/Studio.ardour"):
        xml = ET.parse(path)
        region = xml.find(f"Playlists/Playlist/Region[@id='{fresh['id']}']")
        if region is not None:
            copies.append(path)
            src = xml.find(f"Sources/Source[@id='{region.get('source-0')}']")
            samples = faults.read_pcm(path.parent / "interchange/Studio/audiofiles" / src.get("name"))
            assert fresh["length"] + fresh["offset"] <= len(samples)
            first = samples[0] * 1048576
            assert first.is_integer() and 1 <= first <= 524287
            for i, sample in enumerate(samples):
                assert sample * 1048576 == (first - 1 + i) % 524287 + 1, i
    saved, = copies
    print("PASS cue 98400, local recording, dry PCM, next cue 156000", fresh["length"], flush=True)
    return saved, status["last_capture_xruns"]


def route(call, channel):
    voice = channel("Ника")["id"]
    bed = channel("Этюд")["id"]
    call("console.create", kind="bus", channels=2, count=1, name="Scene", master=True)
    room = channel("Scene")["id"]
    call("console.insert", route=room, uri="urn:ardour:a-reverb", post=False)
    call("console.send", route=voice, target=room, post=True)
    send, = [s for s in channel("Ника")["slots"] if s.get("aux") and s["aux"]["target"] == room]
    call("console.send_gain", route=voice, slot=send["id"], value=.22)
    call("console.insert", route=bed, uri="urn:ardour:a-comp", post=False)

    def comp():
        return next(s for s in channel("Этюд")["slots"] if s["uri"] == "urn:ardour:a-comp")

    target = dict(route=bed, slot=comp()["id"])
    for label, value in (("sidechain", 1.), ("threshold", -38.), ("ratio", 5.)):
        port = next(p for p in comp()["controls"] if label in p["label"].lower())
        call("console.value", **target, index=port["index"], value=value)
    call("console.pin_sidechain", **target, enabled=True)
    call("console.pin_key", **target, source=voice)
    assert comp()["pins"]["keys"][0][0][0] == voice
    call("session.save")
    print("PASS recorded voice with room and separate detector in the VST project", flush=True)
