# SPDX-License-Identifier: GPL-3.0-or-later
"""XTest gestures sent exclusively to the private Xvfb started by test_recording.py."""
import base64
import ctypes as c
import hashlib
import math
import os
from pathlib import Path
import struct
import subprocess
import sys
import time
import wave
import xml.etree.ElementTree as ET

SESSION = Path("/test/Studio/Studio.ardour")
STATE = SESSION.with_name("instant.xml")
ASS = """[Script Info]
Title: Скороговорки
[Events]
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
Dialogue: 0,0:00:02.00,0:00:03.80,Default,Ника,0,0,0,,Три трубы трубят в тумане.
Dialogue: 0,0:00:02.01,0:00:02.65,Default,Ян,0,0,0,,Шесть шустрых шмелей.
Dialogue: 0,0:00:02.04,0:00:02.60,Default,Ника,0,0,0,,Шуршат шины.
Dialogue: 0,0:00:02.04,0:00:02.90,Default,Ника,0,0,0,,Скрипят скрепки.
Dialogue: 1,0:00:02.04,0:00:03.30,Default,Ян,0,0,0,,Пять перепёлок пели.
Dialogue: 0,0:00:02.12,0:00:02.80,Default,Ника,0,0,0,,Ткёт ткач.
Dialogue: 0,0:00:04.20,0:00:05.00,Default,Ян,0,0,0,,Громко гремят грозы.
Dialogue: 0,0:00:05.00,0:00:05.60,Default,Ника,0,0,0,,Пыль по полю ползёт.
""".encode()
ROLES = ("Ника", "Ян")
DEVICE = "Sine Wave 1K, 1/3 Oct"
BACKEND = "Dummy;Normal Speed;" + DEVICE
MAIN = '<Main x="0" y="0" w="1920" h="1080" current-tab="editor"/>'


def prepare(spoken):
    cfg = Path("home/.config/dawlab9")
    cfg.mkdir(parents=True)
    (cfg / ".a9").touch()
    (cfg / ".nevernag").touch()
    (cfg / "instant.xml").write_text(f"<instant><no-memory-warning/>{MAIN}</instant>")
    (cfg / "config").write_text(f"""<Ardour>
<Config><Option name="auto-connect-standard-busses" value="0"/><Option name="hide-dummy-backend" value="0"/></Config>
<Extra><AudioMIDISetup><EngineStates>
<State backend="None (Dummy)" driver="Normal Speed" device="{DEVICE}" input-device="" output-device=""
 sample-rate="48000" buffer-size="1024" n-periods="0" input-latency="0" output-latency="0" lm-input=""
 lm-output="" active="1" use-buffered-io="0" midi-option="1 in, 1 out, Silence" lru="1"><MIDIDevices/></State>
</EngineStates></AudioMIDISetup></Extra></Ardour>""")
    source = Path("Быстро.ass")
    source.write_bytes(ASS)
    subprocess.run(["/studio/bin/dawlab-new-project", "--cli", "--folder", "/test", "--name", "Studio",
                    "--subtitles", source.absolute(), "--roles", *ROLES, "--lead-ms", "500",
                    "--modes", "region", "placeholder"], check=True)
    assert source.read_bytes() == ASS
    source.unlink()
    tree = ET.parse(SESSION)
    assert not tree.findall(".//ExtConnection[@other]") and not tree.findall(".//Region")
    if spoken:
        feeds()
        tree = ET.parse(SESSION)
        assert not tree.findall(".//ExtConnection[@other]")
    # Only the two synthetic inputs of this private Dummy are permitted.
    for port in tree.findall("Routes/Route[@name='Master']/IO[@direction='Output']/Port"):
        ET.SubElement(port, "ExtConnection", {"for": BACKEND})
    objects = ET.SubElement(ET.SubElement(tree.find("Extra"), "UI"), "GUIObjectState")
    for channel, name in enumerate(ROLES, 1):
        route = tree.find(f"Routes/Route[@name='{name}']")
        port, = route.findall("IO[@direction='Input']/Port")
        if not spoken:
            ET.SubElement(port, "ExtConnection", {"for": BACKEND, "other": f"system:capture_{channel}"})
        ET.SubElement(objects, "Object", id="rtav " + route.get("id"), height="105")
    tree.write(SESSION, encoding="utf-8", xml_declaration=True)
    STATE.write_text(f"""<instant>{MAIN}<LastUsedSnapshot name="Studio"/>
<Editor zoom="240" left-frame="0" playhead="0" follow-playhead="0" lab-smooth-follow="0"/></instant>""")


class XImage(c.Structure):
    _fields_ = [(k, c.c_int) for k in ("width", "height", "offset", "format")] + [("data", c.c_void_p)]


class Screen:
    def __init__(self):
        self.x = c.CDLL("libX11.so.6")
        self.xt = c.CDLL("libXtst.so.6")
        self.x.XOpenDisplay.restype = c.c_void_p
        self.x.XGetImage.restype = c.POINTER(XImage)
        self.d = c.c_void_p(self.x.XOpenDisplay(None))
        assert self.d
        self.root = self.x.XDefaultRootWindow(self.d)

    def cursor(self):
        image = self.x.XGetImage(self.d, self.root, 305, 160, 1610, 1, c.c_ulong(-1), 2)
        assert image
        try:
            offset = c.string_at(image.contents.data, 1610 * 4).find(bytes((0, 0, 241)))
            return 305 + offset // 4 if offset >= 0 else None
        finally:
            self.x.XDestroyImage(image)

    def key(self, combo):
        codes = [self.x.XKeysymToKeycode(self.d, self.x.XStringToKeysym(k.encode())) for k in combo.split("+")]
        assert all(codes)
        for down, order in ((1, codes), (0, reversed(codes))):
            for code in order:
                self.xt.XTestFakeKeyEvent(self.d, code, down, 0)
                self.x.XFlush(self.d)
                time.sleep(.04)

    def move(self, x, y):
        self.xt.XTestFakeMotionEvent(self.d, -1, x, y, 0)
        self.x.XFlush(self.d)
        time.sleep(.08)

    def click(self, x, y):
        self.move(x, y)
        for down in (1, 0):
            self.xt.XTestFakeButtonEvent(self.d, 1, down, 0)
            self.x.XFlush(self.d)
            time.sleep(.06)
        self.move(1450, 770)

    def wait(self, test, msg, timeout=4):
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            assert self.proc.poll() is None, msg
            if test():
                return
            time.sleep(.03)
        raise TimeoutError(f"{msg}, x={self.cursor()}")

    def launch(self, name):
        self.log = Path(name)
        with open(name, "wb") as log:
            self.proc = subprocess.Popen(["/studio/start.sh", "-a", "-n", "-c", "isolated-frontend", SESSION],
                                         stdout=log, stderr=log)
        # Move off the edit cursor after GTK maps the editor on Xvfb.
        def visible():
            self.move(1450, 770)
            return self.cursor() is not None

        self.wait(visible, "launch", 20)
        time.sleep(.6)
        maps = Path(f"/proc/{self.proc.pid}/maps").read_text()
        assert "/studio/lib/ardour9/backends/libdummy_audiobackend.so" in maps
        assert "/wine/" not in maps and "wine64" not in maps
        print("launch", self.cursor())

    def close(self):
        self.key("Control_L+q")
        assert self.proc.wait(timeout=12) == 0

    def save(self):
        old = SESSION.stat().st_mtime_ns
        self.key("Control_L+s")

        def published():
            try:
                return SESSION.stat().st_mtime_ns != old
            except FileNotFoundError:
                return False

        self.wait(published, "Ctrl+S")
        return ET.parse(SESSION)


PENDING = SESSION.with_suffix(".pending")
AUDIO = SESSION.parent / "interchange/Studio/audiofiles"
NEXT, PREV = "Alt_L+Page_Down", "Alt_L+Page_Up"


def armed(tree):
    return [r.get("name") for r in tree.findall("Routes/Route")
            if r.find("Controllable[@name='rec-enable'][@value='1']") is not None]


def regions(tree, actor):
    pid = tree.find(f"Routes/Route[@name='{actor}']").attrib["audio-playlist"]
    return tree.findall(f"Playlists/Playlist[@id='{pid}']/Region")


def check(tree, auto=False, back=True, ready=None, speech=False):
    assert armed(tree) == ([ready] if ready else []), armed(tree)
    for name, value in (("auto-play", str(int(auto))), ("auto-return", str(int(back))),
                        ("record-mode", "RecLayered")):
        assert tree.find(f"Config/Option[@name='{name}']").get("value") == value, name
    ext = sorted((p.get("for"), p.get("other")) for p in tree.findall(".//ExtConnection[@other]"))
    allowed = [] if speech else [(BACKEND, f"system:capture_{ch}") for ch in (1, 2)]
    assert ext == allowed, ext
    assert not tree.findall("Routes/Route[@name='Master']/IO[@direction='Output']/Port/Connection")
    doc, = tree.findall("Extra/DAWLabSubtitles")
    assert b"".join(base64.b64decode(c.text, validate=True) for c in doc.findall("Chunk")) == ASS
    assert doc.get("lead-ms") == "500" and doc.get("source") == "Быстро.ass"
    assert len(doc.findall("Track")) == 2
    for i, role in enumerate(ROLES):
        rid = tree.find(f"Routes/Route[@name='{role}']").get("id")
        track = doc.find(f"Track[@id='{rid}']")
        assert track.get("pattern") == r"(?i)\A" + role + r"\z"
        assert (track.get("lead-ms"), track.get("visible"), track.get("lane")) == ("500", "1", str(i))
    assert not regions(tree, "M&E")
    return tree


def read_wav(path, frames):
    assert path.resolve().parent == AUDIO and path.suffix.lower() == ".wav"
    data = path.read_bytes()
    assert struct.unpack_from("<4sI4s", data) == (b"RIFF", len(data) - 8, b"WAVE")
    pos, chunks = 12, {}
    while pos < len(data):
        tag, n = struct.unpack_from("<4sI", data, pos)
        pos += 8
        assert pos + n <= len(data) and tag not in chunks
        chunks[tag] = data[pos:pos+n]
        pos += n + n % 2
    fmt = chunks[b"fmt "]
    assert struct.unpack_from("<HHIIHH", fmt) == (65534, 1, 48000, 192000, 4, 32)
    assert struct.unpack_from("<H", fmt, 24)[0] == 3
    return struct.unpack(f"<{frames}f", chunks[b"data"]), hashlib.sha256(data).hexdigest()


def verify_wav(path, frames, role):
    pcm, digest = read_wav(path, frames)
    rms = math.sqrt(sum(x * x for x in pcm) / frames)
    hz = sum(a < 0 <= b for a, b in zip(pcm, pcm[1:])) * 48000 / frames
    assert .087 < rms < .091 and abs(hz - {"Ника": 396.85, "Ян": 500}[role]) < 2, (role, rms, hz)
    return hz, digest


def inspect(tree, expected):
    ticks = int(tree.find("TempoMap").get("superclocks-per-second"))
    sources = {s.attrib["id"]: s for s in tree.findall("Sources/Source")}
    result = {}
    for role in ROLES:
        starts = []
        for region in regions(tree, role):
            sid = region.attrib["source-0"]
            source = sources[sid]
            assert sid not in result and source.get("captured-for") == role
            duration, start = [int(s[1:]) for s in region.get("length").split("@")]
            frames, rem = divmod(duration * 48000, ticks)
            cs, frac = divmod(start * 100, ticks)
            assert rem == frac == 0 and frames > 48000, (duration, start)
            assert source.get("natural-position") == f"a{start}" and region.get("start") == "a0"
            hz, digest = verify_wav(AUDIO / source.attrib["name"], frames, role)
            result[sid] = (role, cs, frames, region.get("id"), region.get("layering-index"),
                           source.get("name"), digest, hz)
            starts.append(cs)
        assert sorted(starts) == sorted(expected[role]), (role, starts, expected)
    return result


def span(ui, start, end):
    # The playhead alone cannot distinguish simultaneous cues. Ask the editor
    # to select the current line and check the exact persisted interval.
    ui.key("Alt_L+Home")
    time.sleep(.12)
    tree = ui.save()
    ticks = int(tree.find("TempoMap").get("superclocks-per-second"))
    item, = ET.parse(STATE).findall("Editor/Selection/TimelineRange")
    interval = [item.get(k) for k in ("start", "end")]
    assert interval == [f"a{v * ticks // 100}" for v in (start, end)], item.attrib
    print("range", start, end)


def exercise(ui):
    ui.launch("gui.log")
    origin = ui.cursor()
    expected = {role: [] for role in ROLES}
    history = {}

    def select(role):
        ui.click(193, 370 if role == "Ника" else 477)

    def parked(cs):
        want = origin + 2 * cs
        ui.wait(lambda: ui.cursor() == want, f"locate {cs} cs")
        time.sleep(.14)
        assert ui.cursor() == want, (cs, ui.cursor(), want)

    def step(combo, cs):
        ui.key(combo)
        parked(cs)

    def moving(cs, distance):
        positions = []
        limit = time.monotonic() + 4
        while time.monotonic() < limit:
            x = ui.cursor()
            if x is not None and (not positions or positions[-1] != x):
                positions.append(x)
                if len(positions) >= 4 and x >= origin + 2 * (cs + distance):
                    assert abs(positions[0] - origin - 2 * cs) < 70, positions
                    return
            time.sleep(.025)
        raise TimeoutError(f"roll from {cs} cs: {positions}")

    def record(role, cs, back=True):
        nonlocal history
        parked(cs)
        ui.key("Shift_L+b")
        check(ui.save(), ready=role, back=back)
        ui.key("Shift_L+space")
        moving(cs, 154)
        ui.key("space")

        def committed():
            try:
                return len(regions(ET.parse(PENDING), role)) == len(expected[role]) + 1
            except (FileNotFoundError, ET.ParseError):
                return False

        ui.wait(committed, "committed take")
        if back:
            parked(cs)
        ui.key("Shift_L+b")
        expected[role].append(cs)
        saved = inspect(check(ui.save(), back=back), expected)
        assert all(saved[sid] == old for sid, old in history.items()), "prior take changed"
        new, = saved.keys() - history.keys()
        entry = saved[new]
        assert entry[4] == str(len(expected[role]) - 1), entry
        print("capture", role, cs, entry[2], "frames", round(entry[-1], 2), "Hz", new)
        history = saved
        return new

    check(ui.save(), back=False)
    select("Ника")
    for cs in (150, 154):
        step(NEXT, cs)
    span(ui, 204, 260)
    step(NEXT, 154)
    span(ui, 204, 290)
    record("Ника", 154, back=False)
    # With Auto Return off the default action is relative to the stopped
    # playhead. Record that behavior separately from the safe retake workflow.
    step(PREV, 162)
    span(ui, 212, 280)
    print("OBSERVED: after cue end, previous by playhead selects a later ASS row")

    ui.key("7")
    step(PREV, 154)
    span(ui, 204, 290)
    record("Ника", 154)
    step(PREV, 154)
    span(ui, 204, 260)
    step(PREV, 150)
    span(ui, 200, 380)
    record("Ника", 150)
    step(NEXT, 154)
    span(ui, 204, 260)
    step(NEXT, 154)
    span(ui, 204, 290)
    print("PASS same-start ranges in both directions after recording")

    ui.key("Home")
    parked(150)  # Home locates the start of this session, now the earliest take.
    select("Ян")
    step(NEXT, 151)
    span(ui, 201, 265)
    ui.key("Shift_L+b")
    ui.key("Control_L+7")
    check(ui.save(), auto=True, ready="Ян")
    ui.key("Shift_L+r")
    ui.wait(PENDING.exists, "armed")
    check(ET.parse(PENDING), auto=True, ready="Ян")
    step(NEXT, 151)
    ui.key("Shift_L+r")
    ui.key(NEXT)
    moving(154, 82)
    ui.key("space")
    parked(154)
    assert inspect(check(ui.save(), auto=True, ready="Ян"), expected) == history
    ui.key("Control_L+7")
    ui.key("Shift_L+b")
    print("PASS blocked global arm, Auto Play rehearsal with track-only arm")
    span(ui, 204, 330)
    record("Ян", 154)
    step(PREV, 151)
    span(ui, 201, 265)
    record("Ян", 151)
    latest = record("Ян", 151)
    ui.key("Control_L+z")
    expected["Ян"].pop()
    prior = inspect(check(ui.save()), expected)
    assert prior == {k: v for k, v in history.items() if k != latest}
    ui.key("Control_L+y")
    expected["Ян"].append(151)
    assert inspect(check(ui.save()), expected) == history
    print("PASS previous take via Undo, restore both via Redo")
    ui.close()
    ui.launch("reopen.log")
    assert inspect(check(ui.save()), expected) == history
    ui.close()
    final = check(ET.parse(SESSION))
    assert inspect(final, expected) == history
    assert len(final.findall("Sources/Source")) == len(history)
    assert {v[5] for v in history.values()} == {p.name for p in AUDIO.glob("*.wav")}
    print("PASS clean reopen, identical regions, source IDs, PCM and ASS")


def feeds():
    Path("lua").mkdir()
    result = subprocess.run(["/studio/bin/ardour9-lua", "--", "/feeds.lua"],
                            env=dict(os.environ, HOME="/test/lua", LC_ALL="C.UTF-8"),
                            capture_output=True, text=True, timeout=30)
    assert result.returncode == 0 and "READY" in result.stdout.splitlines(), (result.stdout, result.stderr)
    tree = ET.parse(SESSION)
    xml = tree.getroot()
    counter = int(xml.get("id-counter"))
    ticks = int(tree.find("TempoMap").get("superclocks-per-second"))
    lines = [line for line in ASS.decode().splitlines() if line.startswith("Dialogue:")]
    for i, line in enumerate((lines[3], lines[4]), 1):
        role = ROLES[i - 1]
        assert role in line and "0:00:02.04" in line
        text = line.split(",", 9)[-1]
        subprocess.run(["espeak-ng", "-v", "ru", "-p", str(80 if i == 1 else 28),
                        "-s", "320", "-w", "voice.wav", text], check=True)
        wav = AUDIO / f"feed{i}.wav"
        subprocess.run(["ffmpeg", "-v", "error", "-threads", "1", "-i", "voice.wav",
                        "-ar", "48000", "-ac", "1", "-c:a", "pcm_s16le", wav], check=True)
        with wave.open(str(wav)) as stream:
            frames = stream.getnframes()
        print(role, text, frames)
        route = xml.find(f"Routes/Route[@name='Feed{i}']")
        playlist = xml.find("Playlists/Playlist[@id='%s']" % route.get("audio-playlist"))
        ET.SubElement(xml.find("Sources"), "Source", name=wav.name, type="audio", channel="0",
                      id=str(counter+1), flags="CanRename", origin="", gain="1")
        region = dict(name=wav.stem, type="audio", channels="1", start="a0", opaque="1", muted="0",
                      length=f"a{frames*ticks//48000}@a{204*ticks//100}")
        region.update({"source-0": str(counter+1), "master-source-0": str(counter+1),
                       "fade-in-active": "0", "fade-out-active": "0", "scale-amplitude": "1"})
        ET.SubElement(xml.find("Regions"), "Region", region, id=str(counter+2)).set("whole-file", "1")
        ET.SubElement(playlist, "Region", region, id=str(counter+3)).set("whole-file", "0")
        counter += 3
    xml.set("id-counter", str(counter))
    tree.write(SESSION, encoding="utf-8", xml_declaration=True)


def joint_result(tree):
    check(tree, auto=True, speech=True)
    ticks = int(tree.find("TempoMap").get("superclocks-per-second"))
    captures = {}
    for i, role in enumerate(ROLES, 1):
        region, = regions(tree, role)
        source, = tree.findall(f"Sources/Source[@captured-for='{role}']")
        assert source.get("id") == region.get("source-0")
        duration, start = [int(s[1:]) for s in region.get("length").split("@")]
        frames, rem = divmod(duration * 48000, ticks)
        assert not rem and start * 100 == 154 * ticks and region.get("start") == "a0"
        assert source.get("natural-position") == f"a{start}"
        path = AUDIO / source.attrib["name"]
        pcm, digest = read_wav(path, frames)
        with wave.open(str(AUDIO / f"feed{i}.wav")) as stream:
            n = stream.getnframes()
            expected = tuple(v / 32768 for v, in struct.iter_unpack("<h", stream.readframes(n)))
        assert n > 10000 and max(map(abs, expected)) > 0.1
        assert frames > 24000 + n and pcm[24000:24000+n] == expected, role
        assert not any(pcm[:24000]) and not any(pcm[24000+n:]), role
        captures[role] = (frames, source.get("id"), region.get("id"), digest)
    first, second = captures.values()
    assert first[0] == second[0] and first[1] != second[1] and first[3] != second[3]
    return captures


def speech(ui):
    ui.launch("gui.log")
    origin = ui.cursor()
    for y in (477, 370):
        ui.click(193, y)
        ui.key("Shift_L+b")
    assert sorted(armed(ui.save())) == sorted(ROLES)
    for cs in (150, 154, 154):
        ui.key(NEXT)
        ui.wait(lambda: ui.cursor() == origin + 2 * cs, "speech cue")
        time.sleep(.15)
    span(ui, 204, 290)
    ui.key("7")
    ui.key("Control_L+7")
    ui.key("Shift_L+space")
    ui.wait(lambda: (ui.cursor() or 0) >= origin + 345, "recording from 1.54")
    ui.key(NEXT)  # Must not locate while capturing, even with Auto Play enabled.
    ui.wait(lambda: (ui.cursor() or 0) >= origin + 800, "joint capture")
    ui.key("space")
    ui.wait(lambda: ui.cursor() == origin + 308, "auto-return after capture")
    for y in (477, 370):
        ui.click(193, y)
        ui.key("Shift_L+b")
    initial = joint_result(ui.save())
    print("PASS simultaneous speech with Auto Play, exact PCM from frame 24000", initial)
    # Auto Play must roll even though both adjacent cues locate to 1.54.
    ui.key(PREV)
    ui.wait(lambda: (ui.cursor() or 0) > origin + 440, "same-start Auto Play")
    ui.key("space")
    ui.wait(lambda: ui.cursor() == origin + 308, "auto-return after rehearsal")
    span(ui, 204, 260)
    assert joint_result(ui.save()) == initial
    print("PASS previous overlapping line with Auto Play and Auto Return")
    ui.close()
    ui.launch("reopen.log")
    assert joint_result(ui.save()) == initial
    ui.close()
    assert joint_result(ET.parse(SESSION)) == initial
    print("PASS simultaneous speech after reopen without external ASS")


if __name__ == "__main__":
    if (__file__ != "/scenario.py" or Path.cwd() != Path("/test") or os.getenv("HOME") != "/test/home"
            or not os.environ.get("DISPLAY", "").startswith(":") or Path("/dev/snd").exists()):
        raise RuntimeError("Requires the private Xvfb/Dummy launcher")
    spoken = sys.argv[1] == "speech"
    prepare(spoken)
    ui = Screen()
    try:
        (speech if spoken else exercise)(ui)
    except BaseException:
        if hasattr(ui, "log") and ui.log.exists():
            print(ui.log.read_text(errors="replace")[-1400:])
        raise
    finally:
        if hasattr(ui, "proc") and ui.proc.poll() is None:
            ui.proc.terminate()
            ui.proc.wait(timeout=8)
        ui.x.XCloseDisplay(ui.d)
