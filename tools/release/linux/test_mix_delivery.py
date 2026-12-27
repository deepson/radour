# SPDX-License-Identifier: GPL-3.0-or-later
"""Linux MIX-01…04. Verify an installed GPUI/start.sh against an analytic stereo mix."""

import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import signal
import struct
import tempfile
import wave
import xml.etree.ElementTree as ET

from test_delivery_races import staged, without_stage
from test_delivery_roundtrip import Run, expect, snapshot, wav_data


RATE = 48000
TICK = 282240000 // RATE
SPAN = (7, 27041)
# The second clip starts exactly one processing block into SPAN.
CLIPS = {"A": (9, 26997, 17), "B": (4103, 24450, 31)}
IDS = {"A": 11, "B": 21, "Voice": 31, "Room": 41, "Sum": 51, "Master": 26}
OUTPUTS = ("Voice", "Room", "Sum", "Master")


def route(name, trim, gain, phase, balance, muted):
    """Emit the saved controls. Pan automation crosses centre inside a silent gap."""
    ident = IDS[name]
    track, master = name in CLIPS, name == "Master"
    flags = "AudioTrack" if track else "MasterOut" if master else "AudioBus"
    node = ET.fromstring(f"""
<Route id="{ident}" name="{name}" version="7003" default-type="audio"
       active="1" disk-io-point="DiskIOPreFader">
  <PresentationInfo flags="{flags}" order="{ident}"/>
  <Controllable name="solo" value="0" self-solo="0" soloed-by-upstream="0" soloed-by-downstream="0"/>
  <Controllable name="solo-safe" value="0" solo-safe="0"/>
  <Controllable name="solo-iso" value="0" solo-isolated="0"/>
  <Controllable name="mute" value="{int(muted)}"/>
  <MuteMaster mute-point="Main" muted="{int(muted)}"/>
  <Controllable name="phase" value="{phase}" phase-invert="{phase:02b}"/>
  <Pannable>
    <Controllable name="pan-azimuth" value="{balance}"/>
    <Controllable name="pan-width" value="0"/>
  </Pannable>
</Route>""")
    if track:
        node.set("mode", "Normal")
        node.set("audio-playlist", str(ident + 100))
        ET.SubElement(node, "Controllable", name="monitor", value="0", monitoring="")
        ET.SubElement(node, "Controllable", name="rec-enable", value="0")
        for kind in ("diskwriter", "diskreader"):
            ET.SubElement(node, "Processor", type=kind, active="1")
    else:
        node.set("strict-io", str(int(master)))
        node.set("meter-point", "MeterOutput")
        if master:
            node.set("volume-applies-to-output", "1")
            ET.SubElement(node, "Controllable", name="mastervolume", value="1")
        else:
            ET.SubElement(node, "Processor", type="intreturn", active="1")

    ET.SubElement(node, "Processor", type="polarity", active="1")
    for kind, control, level in (("trim", "trim", trim), ("amp", "gain", gain)):
        processor = ET.SubElement(node, "Processor", type=kind, active="1")
        play = (name, control) in (("Voice", "gain"), ("Room", "trim"))
        ET.SubElement(processor, "Controllable", name=control+"control", value="1" if play else str(level))
        if play:
            after = .25 if control == "gain" else 1
            points = f"a0 {level} a{12288*TICK} {after}"
            automation(ET.SubElement(processor, "Automation"), control, points, "Discrete")
    if name == "Room":
        pan = node.find("Pannable")
        for axis in ("elevation", "frontback", "lfe"):
            ET.SubElement(pan, "Controllable", name="pan-"+axis, value="0")
        group = ET.SubElement(pan, "Automation")
        automation(group, "pan-azimuth", f"a0 0.75 a{13568*TICK} 0.75 a{15872*TICK} 0.25")
        for axis in ("width", "elevation", "frontback", "lfe"):
            automation(group, "pan-"+axis)
    node.append(ET.fromstring(f"""
<Processor type="main-outs" active="1" role="Main" own-input="1" own-output="0" output="{name}">
  <PannerShell bypassed="0" user-panner="" linked-to-route="1"/>
</Processor>"""))
    for offset, label, port in ((1, "Input", "in"), (2, "Output", "out")):
        io = ET.SubElement(node, "IO", id=str(ident+offset), name=name, direction=label,
                           **{"default-type": "audio"})
        for ch in (1, 2):
            ET.SubElement(io, "Port", type="audio", direction=label, name=f"{name}/audio_{port} {ch}")
    return node


def automation(group, parameter, points=None, style="Linear"):
    line = ET.SubElement(group, "AutomationList", state="Play", **{
        "automation-id": parameter, "interpolation-style": style, "time-domain": "AudioTime"})
    if points:
        ET.SubElement(line, "events").text = points


def connect(xml, src, dst, swap=False):
    for i in (1, 2):
        output = f"{src}/audio_out {i}"
        inlet = f"{dst}/audio_in {3-i if swap else i}"
        for a, b in ((output, inlet), (inlet, output)):
            ET.SubElement(xml.find(f".//Port[@name='{a}']"), "Connection", other=b)


def sample(name, frame):
    # Alternating signs, unrelated periods and off-centre impulses. No
    # interpolation is needed in the oracle. Both inputs are zero on the ramp.
    if 11776 <= frame < 18176:
        return 0, 0
    if name == "A":
        return (23040 if frame == 8199 else frame*103 % 6007-3003,
                -20480 if frame == 24583 else frame*31 % 7027-3513)
    return (27648 if frame == 4103 else frame*199 % 8047-4023,
            -28672 if frame == 21511 else frame*43 % 9043-4521)


def media(folder, name, begin, end, offset):
    path = folder / f"Источник {name}.wav"
    with wave.open(str(path), "wb") as stream:
        stream.setparams((2, 2, RATE, 0, "NONE", "not compressed"))
        # Nonzero guards distinguish clip bounds from accidental whole-file playback.
        stream.writeframes(b"".join(struct.pack("<hh", *sample(name, i))
                                    for i in range(begin-offset, end+128)))
    return path


def project(root, muted=False):
    title = "Три шины"
    folder = root/title
    audio = folder/"interchange"/title/"audiofiles"
    audio.mkdir(parents=True, exist_ok=True)
    xml = ET.fromstring(f"""<Session name="{title}" sample-rate="{RATE}" version="7003">
      <Config/><TempoMap superclocks-per-second="282240000"/>
      <Sources/><Routes/><Playlists/></Session>""")
    for name, (begin, end, offset) in CLIPS.items():
        path = media(audio, name, begin, end, offset)
        ident = IDS[name]
        for channel in (0, 1):
            ET.SubElement(xml.find("Sources"), "Source", name=path.name, type="audio",
                          channel=str(channel), id=str(ident+200+channel))
        playlist = ET.SubElement(xml.find("Playlists"), "Playlist", type="audio", id=str(ident+100))
        ET.SubElement(playlist, "Region", id=str(ident+300), name=name, type="audio", channels="2",
                      length=f"a{(end-begin)*TICK}@a{begin*TICK}", start=f"a{offset*TICK}", **{
                          "source-0": str(ident+200), "source-1": str(ident+201),
                          "fade-in-active": "0", "fade-out-active": "0"})
    # Neither a topological ordering nor an ordering by presentation number.
    for spec in (("Master", 1, .5, 0, .25), ("Room", .5, 1, 0, .5), ("A", .5, .5, 1, .25),
                 ("Sum", 1, .5, 1, .5), ("B", 1, .5, 2, .75), ("Voice", 1, .5, 2, .5)):
        xml.find("Routes").append(route(*spec, muted and spec[0] == "B"))
    connect(xml, "A", "Voice", swap=True)
    connect(xml, "A", "Room")
    connect(xml, "B", "Room")
    connect(xml, "Voice", "Sum")
    connect(xml, "Room", "Sum", swap=True)
    connect(xml, "Voice", "Master")
    connect(xml, "Sum", "Master")
    connect(xml, "B", "Master", swap=True)
    session = folder/(title+".ardour")
    ET.ElementTree(xml).write(session, encoding="utf-8")
    return session, audio/"Источник B.wav"


FLOAT = struct.Struct("<f")


def f32(value):
    return FLOAT.unpack(FLOAT.pack(value))[0]


# Amp::run (libs/ardour/amp.cc) uses a 25 Hz one-pole smoother. At a fixed
# target it stops advancing when the update falls below half one f32 spacing.
# The step has 5888 silent frames to settle, so the audible plateaus have
# closed forms. A seek past the step starts directly at the new target.
RESIDUAL = math.floor(.5*RATE/156.825)
TAIL_GAIN = .25 + RESIDUAL*2**-25
TAIL_TRIM = 1 - RESIDUAL*2**-24


def reference(frame, muted, origin):
    # Direct equations, independent of graph traversal and XML parsing.
    def clip(name):
        start, end, _ = CLIPS[name]
        if start <= frame < end:
            left, right = sample(name, frame)
            return left/32768, right/32768
        return 0, 0

    x, y = clip("A")
    a, b = -x/4, y/8
    x, y = (0, 0) if muted else clip("B")
    c, d = x/4, -y/2
    if frame < 15872:
        voice = b/2, -a/2
        room = (a+c)/4, (b+d)/2
    else:
        gain, trim = (.25, 1) if origin > 12288 else (TAIL_GAIN, TAIL_TRIM)
        voice = f32(b*gain), f32(-a*gain)
        room = f32((a+c)*trim), f32((b+d)*trim)/2
    total = -f32(voice[0]+room[1])/2, f32(voice[1]+room[0])/2
    # On Master the registered port order is Sum, B, Voice.
    master = (f32(f32(total[0]+d)+voice[0])/2,
              f32(f32(total[1]+c)+voice[1])/4)
    return dict(Voice=voice, Room=room, Sum=total, Master=master)


def command(session, name, target, span=SPAN):
    analyze = target.suffix == ".jsonl"
    action, flag = ("--analyze-mix", "--profile") if analyze else ("--render-mix", "--out")
    return (action, session, IDS[name], flag, target, "--range", *span,
            *(("--edges", "strict") if analyze else ("--bwf",)))


def peak(report, values, start):
    position = max(range(len(values)), key=lambda i: abs(values[i]))
    amplitude = abs(values[position])
    if not amplitude:
        expect(report, peak_frame=None, peak_channel=None, sample_peak_dbfs=None)
    else:
        expect(report, peak_frame=start+position//2, peak_channel=position % 2)
        assert abs(report["sample_peak_dbfs"] - 20*math.log10(amplitude)) < 1e-4, report
    expect(report, full_scale_samples=0)


def verify_pcm(out, span, values):
    start, end = span
    actual = wav_data(out, RATE, 32, end-start, start)
    expected = struct.pack(f"<{len(values)}f", *values)
    if actual != expected:
        for i, (found,) in enumerate(struct.iter_unpack("<f", actual)):
            if actual[4*i:4*i+4] != expected[4*i:4*i+4]:
                raise AssertionError(f"{out.name} frame={start+i//2} channel={i%2} "
                                     f"expected={values[i]} actual={found}")
        raise AssertionError("different PCM lengths")


def verify_output(run, session, name, label, muted=False, span=SPAN):
    start, end = span
    values = [v or 0. for i in range(start, end) for v in reference(i, muted, start)[name]]
    out = run.root / f"{label} {name}.wav"
    profile = out.with_suffix(".jsonl")
    report = run.client(*command(session, name, profile, span), new=profile)
    expect(report, point="mix", bus=str(IDS[name]), start=start, end=end, local_spline=False)
    assert "track" not in report
    expect(report["levels"], rate=RATE, channels=2, frames=end-start)
    active = [start+i//2 for i, value in enumerate(values) if value]
    expect(report["edges"], signal_range=[active[0], active[-1]+1] if active else None)
    peak(report["profile"], values, start)
    expect(report["levels"], sample_peak_dbfs=report["profile"]["sample_peak_dbfs"])
    points = [json.loads(row) for row in profile.read_text(encoding="utf-8").splitlines()]
    step = RATE//10
    assert len(points) == report["profile"]["points"] == (end-start+step-1)//step
    for i, point in enumerate(points):
        first = start+i*step
        last = min(first+step, end)
        expect(point, start=first, end=last, partial=last-first < step)
        peak(point, values[2*(first-start):2*(last-start)], first)

    before = snapshot(run.root)
    result = run.process(run.launcher, *command(session, name, out, span))
    assert result.stdout and not result.stderr, result
    after = snapshot(run.root)
    assert out not in before and out.is_file() and not out.is_symlink()
    del after[out]
    assert before == after, name
    verify_pcm(out, span, values)
    print(f"PASS {label} {name} [{start}, {end}) {len(values)} f32 values, {len(points)} peaks")
    return len(values)


def normalized(run, session, target, limited):
    """The second pass must restart all upstream strips, including the shared ones."""
    start, end = SPAN
    report = run.client("--analyze-mix", session, IDS["Master"], "--range", start, end)
    expect(report, point="mix", bus=str(IDS["Master"]), start=start, end=end)
    out = run.root/f"Master {target} LUFS.wav"
    render = run.client(*command(session, "Master", out), "--normalize", target, "--ceiling", -1, new=out)
    expect(render, point="mix", frames=end-start, container="WAV", rf64=False, saturated_samples=0)
    result = render["normalization"]
    plan = result["plan"]
    expect(plan, before=report["levels"], target_lufs=target, ceiling_dbtp=-1)
    expect(result, encoded_target_met=not limited)
    expect(result["float_verification"], outcome="peak_limited" if limited else "target_met")
    encoded = result["encoded"]
    expect(encoded, channels=2, rate=RATE, frames=end-start)
    assert encoded["true_peak_dbtp"] <= -1
    # In this fixture all complete loudness windows stay above the gates.
    # A single linear gain must shift both measurements by the same dB.
    for field in ("integrated_lufs", "true_peak_dbtp"):
        assert abs(encoded[field]-plan["before"][field]-plan["gain_db"]) < 1e-4, field
    if limited:
        assert encoded["integrated_lufs"] < target-.01 and encoded["true_peak_dbtp"] > -1.01
    else:
        assert abs(encoded["integrated_lufs"]-target) < .01
    gain = plan["gain_linear"]
    assert math.isfinite(gain) and gain > 0 and abs(20*math.log10(gain)-plan["gain_db"]) < 1e-8
    values = [(v or 0.)*gain for i in range(start, end) for v in reference(i, False, start)["Master"]]
    verify_pcm(out, SPAN, values)
    print(f"PASS two-pass Master target={target} measured={encoded['integrated_lufs']:.3f} LUFS, "
          f"{encoded['true_peak_dbtp']:.3f} dBTP, {result['float_verification']['outcome']}")
    return len(values)


def refuse_pair(run, session, reason, name="Master"):
    for suffix in (".wav", ".jsonl"):
        target = run.root / (reason+suffix)
        run.client(*command(session, name, target), codes=(1,))
        assert not os.path.lexists(target), reason


def unsupported(run, session):
    original = session.read_bytes()
    checked = 0
    for reason in ("plugin", "missing-pan", "solo", "send", "external", "cycle", "half-edge",
                   "duplicate-port", "monitor"):
        xml = ET.fromstring(original)
        room = xml.find("./Routes/Route[@name='Room']")
        if reason == "plugin":
            ET.SubElement(room, "Processor", type="lv2", active="1")
        elif reason == "missing-pan":
            lists = room.find("./Pannable/Automation")
            lists.remove(lists.find("./AutomationList[@automation-id='pan-width']"))
        elif reason == "solo":
            solo = xml.find("./Routes/Route[@name='B']/Controllable[@name='solo']")
            solo.set("self-solo", "1")
            solo.set("value", "1")
        elif reason == "send":
            ET.SubElement(room, "Processor", type="intsend", role="Aux", target="26", active="1")
        elif reason == "external":
            port = room.find(".//Port[@name='Room/audio_in 2']")
            ET.SubElement(port, "ExtConnection", other="external:in", **{"for": "JACK"})
        elif reason == "cycle":
            connect(xml, "Sum", "Room")
        elif reason == "half-edge":
            port = room.find(".//Port[@name='Room/audio_in 1']")
            port.remove(port.find("Connection"))
        elif reason == "duplicate-port":
            room.find(".//Port[@name='Room/audio_in 2']").set("name", "Room/audio_in 1")
        else:
            ET.SubElement(xml.find("Config"), "Option", name="use-monitor-section", value="1")
        ET.ElementTree(xml).write(session, encoding="utf-8")
        refuse_pair(run, session, reason)
        if reason == "plugin":
            # Room is not upstream of Voice. A failure at Master must not
            # require replacing the saved mix with a raw playlist everywhere.
            checked += verify_output(run, session, "Voice", "unaffected")
    session.write_bytes(original)
    refuse_pair(run, session, "track-as-bus", name="A")
    print("PASS unsupported graphs and selection of a track instead of a bus")
    return checked


def collisions(run, session, source):
    for suffix in (".wav", ".jsonl"):
        for kind in ("earlier", "file", "directory", "link", "dangling"):
            out = run.root / (kind+suffix)
            if kind == "earlier":
                # A different bus tries to take the name of a checked output.
                out = run.root / ("full Voice"+suffix)
                assert out.is_file()
            elif kind == "file":
                out.write_bytes(b"other export")
            elif kind == "directory":
                out.mkdir()
            elif kind == "link":
                out.symlink_to(source)
            else:
                out.symlink_to(run.root/"must remain absent")
            run.client(*command(session, "Master", out), codes=(1,))
        # A single CLI request owns exactly one output name.
        flag = "--profile" if suffix == ".jsonl" else "--out"
        run.client(*command(session, "Master", run.root/("one"+suffix)),
                   flag, run.root/("two"+suffix), codes=(1,))
    run.client(*command(session, "Master", source), codes=(1,))
    print("PASS existing WAV and profile, directories, symlinks, source as destination")


def missing(run, session, source):
    original = source.read_bytes()
    source.unlink()
    refuse_pair(run, session, "missing")
    source.write_bytes(original[:-4096])
    refuse_pair(run, session, "truncated")
    # Keep a valid RIFF header but make the source too short for the region.
    with wave.open(str(source), "wb") as stream:
        stream.setparams((2, 2, RATE, 0, "NONE", "not compressed"))
        stream.writeframes(bytes(4*4096))
    refuse_pair(run, session, "short")
    source.write_bytes(original)
    print("PASS missing, truncated and short valid source on the second branch")


def during_publication(run, session, source):
    """Stop only this CLI child on IN_CREATE after both audio inputs were opened."""
    original = source.read_bytes()
    for change in ("edit", "replace", "remove", "session", "conflict"):
        for suffix in (".wav", ".jsonl"):
            out = run.root / ("late-"+change+suffix)
            # Extra silence keeps the staging window open even on fast hosts.
            args = command(session, "Master", out, (SPAN[0], RATE*10+SPAN[0]))
            with staged(run, args, out) as (proc, stage):
                before_xml = session.read_bytes()
                if change == "conflict":
                    out.write_bytes(b"other writer")
                elif change == "remove":
                    source.unlink()
                elif change == "session":
                    session.write_bytes(before_xml+b"\n")
                else:
                    before = source.stat()
                    if change == "replace":
                        replacement = source.with_suffix(".new")
                        replacement.write_bytes(original)
                        replacement.replace(source)
                    with source.open("r+b") as stream:
                        stream.seek(2048)
                        stream.write(bytes(x ^ 0x55 for x in original[2048:2052]))
                    os.utime(source, ns=(before.st_atime_ns, before.st_mtime_ns))
                    assert source.stat().st_size == before.st_size
                    assert source.stat().st_mtime_ns == before.st_mtime_ns
                    assert (before.st_ino == source.stat().st_ino) == (change == "edit")
                saved = without_stage(run.root, stage)
                proc.send_signal(signal.SIGCONT)
                stdout, stderr = proc.communicate(timeout=20)
                assert proc.returncode == 1 and not stdout and stderr.startswith(b"Radour:"), (
                    change, suffix, proc.returncode, stdout, stderr)
                if change in ("edit", "replace", "remove"):
                    assert "Звуковой источник" in stderr.decode(), (change, stderr)
                assert snapshot(run.root) == saved, (change, suffix)
                run.rejections += 1
            if change == "session":
                session.write_bytes(before_xml)
            elif change != "conflict":
                source.write_bytes(original)
    print("PASS post-open source edit, replacement, loss, XML change and last-moment conflicts")


def check(launcher, root):
    run = Run(launcher, root)
    session, source = project(root)
    graph = run.client("--list-playlists", session)
    expect(graph, rate=RATE)
    assert len(graph["buses"]) == len(OUTPUTS)
    assert {(b["name"], b["id"], b["master"]) for b in graph["buses"]} == {
        (name, str(IDS[name]), name == "Master") for name in OUTPUTS}
    checked = sum(verify_output(run, session, name, "full") for name in OUTPUTS)
    checked += normalized(run, session, -31, limited=False)
    checked += normalized(run, session, -23, limited=True)
    checked += verify_output(run, session, "Master", "seek", span=(8198, 20503))
    checked += verify_output(run, session, "Master", "restart", span=(18177, 26999))
    checked += verify_output(run, session, "Room", "gap", span=(11776, 18176))
    project(root, muted=True)
    checked += verify_output(run, session, "Master", "mute", muted=True)
    project(root)
    checked += unsupported(run, session)
    collisions(run, session, source)
    missing(run, session, source)
    during_publication(run, session, source)
    checked += verify_output(run, session, "Master", "retry")
    print(f"PASS MIX delivery, {checked} exact f32 values, {run.rejections} verified refusals")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("launcher", type=Path, help="installed GPUI/start.sh")
    args = parser.parse_args()
    if not __debug__:
        parser.error("checks require Python without -O")
    launcher = args.launcher.resolve(strict=True)
    manifest = (launcher.parent/"SHA256SUMS").read_text(encoding="utf-8").splitlines()
    for path in (launcher, launcher.parent/"bin/daw-lab"):
        with path.open("rb") as stream:
            value = hashlib.file_digest(stream, "sha256").hexdigest()
        name = path.relative_to(launcher.parent)
        assert f"{value}  {name}" in manifest, f"unverified {name}"
        print(f"SHA256 {name} {value}", flush=True)
    with tempfile.TemporaryDirectory(prefix="radour-mix-") as folder:
        check(launcher, Path(folder).resolve())


if __name__ == "__main__":
    main()
