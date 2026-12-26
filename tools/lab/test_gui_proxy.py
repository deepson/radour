#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Exercise the installed DAW Lab proxy via XTest on test_gui's private Xvfb/Dummy.

Run python3 -B tools/lab/test_gui_proxy.py --keep NEW_DIRECTORY [studio].
Run test_gui_proxy_offline.py separately to check the fixture without X11.
"""
import argparse
import base64
import csv
import ctypes as c
import hashlib
import os
from pathlib import Path
import struct
import subprocess
import tempfile
import time
import xml.etree.ElementTree as ET

SESSION = Path("/test/Studio/Studio.ardour")
MOVIE = Path("/test/home/monitor.mkv")
CACHE = Path("/test/home/.cache/dawlab-video-v1")
MX, MY = 1355 - 360, 678 - 267
WIDTH, HEIGHT = 720, 340
BRIGHT = bytes(int(i >= 190) for i in range(256))
LOOPS = 32
FRAMES = 96
ASS = r"""[Script Info]
ScriptType: v4.00+
PlayResX: 640
PlayResY: 360
[V4+ Styles]
Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding
Style: Default,DejaVu Sans,46,&H00FFFFFF,&H00FFFFFF,&H00000000,&H80000000,0,0,0,0,100,100,0,0,1,2,1,2,20,20,20,1
[Events]
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
Dialogue: 0,0:00:02.30,0:00:02.60,Default,Ника,0,0,0,,{\an5\pos(320,312)\1c&H00FFFF&}НИКА
Dialogue: 0,0:00:05.00,0:00:05.70,Default,Ян,0,0,0,,{\an5\pos(320,312)\1c&HFFFF00&}ЯН
Dialogue: 0,0:00:08.70,0:00:09.10,Default,Ника,0,0,0,,{\an5\pos(320,312)\1c&HFF00FF&}ПЛАН
Dialogue: 0,0:00:13.20,0:00:13.70,Default,Ника,0,0,0,,{\an5\pos(320,312)\1c&H00FF00&}СНЯТО
"""


def movie(path, *, env=None):
    # A lossless 4:4:4 chroma grating becomes uniform in a 4:2:0 proxy.
    # Repeat the short stream by remuxing to allow cancellation during writing.
    raw = bytearray()
    for i in range(FRAMES):
        bits = [1, 0] + [(i >> bit) & 1 for bit in range(12)] + [0, 1]
        stripe = b"".join(bytes([235 if bit else 16]) * 20 for bit in bits)
        raw += bytes([40]) * 320 * 10 + stripe * 30 + bytes([40]) * 320 * 20
        raw += bytes([126]) * 320 * 40 + bytes([40]) * 320 * 80
        raw += bytes([128]) * 320 * 180  # U
        raw += bytes([128]) * 320 * 60 + bytes([60, 196]) * 160 * 40 + bytes([128]) * 320 * 80
    short = path.with_suffix(".short.mkv")
    ff = ["ffmpeg", "-v", "error", "-nostdin", "-n", "-filter_threads", "1"]
    subprocess.run([*ff, "-f", "rawvideo", "-pix_fmt", "yuv444p", "-s", "320x180", "-r", "10",
                    "-i", "pipe:0", "-vf", r"setpts=N+9*gt(N\,10)+max(0\,N-31)", "-fps_mode", "vfr",
                    "-c:v", "libx264", "-threads", "1", "-g", "96", "-qp", "0", "-x264-params",
                    "scenecut=0:open-gop=0", short], input=raw, env=env, check=True, timeout=20)
    srt = b"1\n00:00:12,200 --> 00:00:12,700\nEMBEDDED SUBRIP\n"
    subprocess.run([*ff, "-stream_loop", str(LOOPS - 1), "-i", short, "-f", "srt", "-i", "pipe:0",
                    "-map", "0:v", "-map", "1:s", "-c", "copy", "-output_ts_offset", "5", path],
                   input=srt, env=env, check=True, timeout=20)
    short.unlink()


def configure(session, path):
    tree = ET.parse(session)
    tree.find("Config/Option[@name='auto-play']").set("value", "0")
    ticks = int(tree.find("TempoMap").attrib["superclocks-per-second"])
    cues = tree.find("Extra/DAWLabSubtitles")
    cues.set("source", str(session.with_suffix(".ass")))
    for target in [cues, *cues.findall("Track")]:
        target.attrib.update({"lead-ms": "0", "offset-ms": "0"})
    session.with_suffix(".ass").write_text(ASS, encoding="utf-8")
    chunk, = cues.findall("Chunk")
    chunk.text = base64.b64encode(ASS.encode()).decode()
    tree.write(session, encoding="utf-8", xml_declaration=True)
    view = session.parent / "instant.xml"
    tree = ET.parse(view)
    tree.find("DAWLabMonitor").attrib.update({"video": str(path), "source": "1", "start-ms": "1000",
                                              "above": "1", "compact": "0"})
    tree.find("Editor").attrib.update({"nudge-clock-value": f"a{ticks // 10}@a0",
                                       "zoom": "600", "follow-playhead": "0"})
    tree.write(view, encoding="utf-8", xml_declaration=True)


def isolated():
    if (__file__ != "/scenario.py" or Path.cwd() != Path("/test") or os.getenv("HOME") != "/test/home"
            or not os.getenv("DISPLAY", "").startswith(":") or os.getenv("ARDOUR_BACKEND_PATH") != "/test/only-dummy"):
        raise RuntimeError("Run through test_gui.run_isolated")


def prepare():
    isolated()
    if CACHE.exists():
        raise RuntimeError("Expected a fresh profile")
    movie(MOVIE)
    configure(SESSION, MOVIE)


def expected(tick):
    # Session ticks are 100 ms. Video starts at 1 s, container PTS at 5 s.
    # Frame 10 spans session [2,3) s. From 5 s the step doubles to 200 ms.
    if tick < 20:
        ident = max(0, tick - 10)
    elif tick < 30:
        ident = 10
    elif tick < 50:
        ident = tick - 19
    else:
        ident = 31 + (tick - 50) // 2
    for start, end, colour in ((23, 26, 6), (50, 57, 3), (87, 91, 5), (132, 137, 2)):
        if start <= tick < end:
            return ident, colour
    return ident, 0


def decode(pixels):
    """One BGRX crop, starting at y=55, contains ID, grating and ASS together."""
    if len(pixels) != WIDTH * HEIGHT * 4:
        raise ValueError("Unexpected XImage length")
    cells = [pixels[((2 * i + 1) * WIDTH // 32) * 4 + 1] for i in range(16)]
    bits = [v >= 190 for v in cells]
    if any(60 < v < 190 for v in cells) or bits[:2] != [1, 0] or bits[-2:] != [0, 1]:
        return None, None, "blank", None
    ident = sum(bit << i for i, bit in enumerate(bits[2:14]))
    start = ((175 - 55) * WIDTH + 200) * 4
    red = pixels[start + 2:start + 320 * 4:4]
    contrast = max(red) - min(red)
    kind = "ambiguous"
    if contrast >= 85:
        kind = "original"
    elif contrast <= 12 and 95 <= min(red) <= 165:
        kind = "proxy"
    text = pixels[(310 - 55) * WIDTH * 4:(390 - 55) * WIDTH * 4]
    colour = sum(1 << i for i in range(3) if text[i::4].translate(BRIGHT).count(1) >= 100)
    return ident, colour, kind, contrast


def empty_screen(pixels):
    """The GTK dialog has a two-pixel frame around its black drawing area."""
    ident = decode(pixels)[0]
    if ident is not None:
        raise AssertionError(f"Frame {ident} shown before accepting the saved path")
    for y in range(16):
        begin = (y * WIDTH + 2) * 4
        end = ((y + 1) * WIDTH - 2) * 4
        for channel in range(3):  # BGR, ignore XImage padding
            if any(pixels[begin + channel:end:4]):
                return False
    return True


def queue_state(cache, ready):
    # Single writer in a new private cache. Retry the observation if rename or
    # cancellation raced with stat, never count a torn snapshot as idle.
    if not cache.exists():
        return "idle", 0
    files = list(cache.iterdir())
    if not files:
        return "idle", 0
    # The no-replace publisher links the completed inode before dropping
    # its temporary name. Two distinct files still indicate an error.
    if len(files) == 2 and ready in files:
        other, = (file for file in files if file != ready)
        try:
            if other.name.startswith(".part-") and other.samefile(ready):
                return "publishing", ready.stat().st_size
        except FileNotFoundError:
            return "changing", 0
    if len(files) != 1:
        raise AssertionError(f"Unexpected concurrent proxy files {files}")
    entry, = files
    try:
        size = entry.stat().st_size
    except FileNotFoundError:
        return "changing", 0
    if entry == ready and size > 0:
        return "ready", size
    if entry.name.startswith(".part-"):
        return "writing", size
    raise AssertionError(f"Unexpected cache entry {entry}, expected {ready}")


def wait_for(phase, sample, accepts, *, timeout=5, stable=.16, interval=.012,
             clock=time.monotonic, sleep=time.sleep):
    start = clock()
    since = None
    changes = []
    while clock() - start < timeout:
        value = sample()
        now = clock()
        if now - start >= timeout:
            break
        if not changes or changes[-1][1] != value:
            changes.append((round(now - start, 3), value))
            changes = changes[-12:]
        if accepts(value):
            if since is None:
                since = now
            if now - since >= stable:
                return value
        elif since is not None:
            raise AssertionError(f"{phase} lost target after reaching it: {changes}")
        sleep(interval)
    raise TimeoutError(f"{phase} after {timeout} s, last observations {changes}")


def identity(path):
    stat = path.stat()
    return stat.st_ino, stat.st_mtime_ns, stat.st_size


def verify_index(path, source, count):
    # Version 1 is native-endian, fixed-width. Check publication independently
    # of the C++ reader and compare every PTS to the generated time schedule.
    footer = struct.Struct("=Q32s11qQ")
    entry = struct.Struct("=qQ32s")
    with path.open("rb") as stream:
        index_at = stream.seek(-32 - footer.size - count * entry.size, os.SEEK_END)
        table = stream.read(count * entry.size)
        meta = stream.read(footer.size)
        if hashlib.sha256(table + meta).digest() != stream.read(32):
            raise AssertionError("Index checksum")
    magic, digest, stream_id, num, den, start, duration, w, h, _, _, pw, ph, frames = footer.unpack(meta)
    if (magic != 0x4441575052580001 or digest != hashlib.sha256(source.read_bytes()).digest()
            or (stream_id, num, den, start, w, h, pw, ph, frames) != (0, 1, 1000, 5000, 320, 180, 320, 180, count)):
        raise AssertionError("Unexpected proxy footer or source key")
    last = 0
    for i, (pts, end, _) in enumerate(entry.iter_unpack(table)):
        loop, frame = divmod(i, FRAMES)
        # 96 frames, the last at 16.8 s with a 100 ms final duration.
        want = 5000 + loop * 16900 + 100 * (frame + 9 * (frame > 10) + max(0, frame - 31))
        if pts != want or not last < end <= index_at:
            raise AssertionError(f"Bad proxy entry {i}, PTS {pts} expected {want}, bytes {last}..{end}")
        last = end
    if last != index_at or duration <= pts - start:
        raise AssertionError("Truncated proxy")


def saved_state(session=SESSION):
    view = ET.parse(session.parent / "instant.xml")
    monitor = view.find("DAWLabMonitor")
    if (monitor.get("video") != str(MOVIE) or monitor.get("source") != "1"
            or monitor.get("start-ms") != "1000" or "proxy" in monitor.attrib):
        raise AssertionError(monitor.attrib)
    return int(view.find("Editor").attrib["playhead"])


class Screen:
    """Same private XTest surface and editor coordinates as test_gui_monitor."""
    def __init__(self, proc, x, xt, display, key, report):
        self.proc, self.x, self.xt, self.d, self.key = proc, x, xt, display, key
        self.root = x.XDefaultRootWindow(display)
        self.ready = CACHE / (hashlib.sha256(MOVIE.read_bytes()).hexdigest() + ".proxy")
        self.report = report
        self.csv = csv.writer(report)
        self.csv.writerow(("phase", "session_ms", "frame", "ass_rgb_mask", "source",
                           "red_span", "cursor_px", "cache", "bytes", "wait_ms"))

    def move(self, px, py):
        self.xt.XTestFakeMotionEvent(self.d, -1, px, py, 0)
        self.x.XFlush(self.d)

    def click(self, px, py):
        self.move(px, py)
        for down in (1, 0):
            self.xt.XTestFakeButtonEvent(self.d, 1, down, 0)
            self.x.XFlush(self.d)
            if down:
                time.sleep(.025)

    def editor(self):
        self.click(193, 371)  # Ника
        self.move(860, 678)
        time.sleep(.08)

    def toggle(self):
        self.click(MX + 490, MY + 420)
        self.move(860, 678)  # Never cover a sampled region with a tooltip.

    def tap(self, keys):
        codes = [self.x.XKeysymToKeycode(self.d, self.x.XStringToKeysym(k.encode())) for k in keys.split("+")]
        if not all(codes):
            raise ValueError(keys)
        for state, order in ((1, codes), (0, reversed(codes))):
            for code in order:
                self.xt.XTestFakeKeyEvent(self.d, code, state, 0)
        self.x.XFlush(self.d)

    def capture(self, px, py, width, height):
        if self.proc.poll() is not None:
            raise RuntimeError(f"DAW Lab exited with {self.proc.returncode}")
        image = self.x.XGetImage(self.d, self.root, px, py, width, height, c.c_ulong(-1), 2)
        if not image:
            raise RuntimeError("Cannot read the private Xvfb screen")
        try:
            return c.string_at(image.contents.data, width * height * 4)
        finally:
            self.x.XDestroyImage(image)

    def cursor(self):
        row = self.capture(320, 150, 1520, 1)
        offset = row.find(bytes((0, 0, 241)))
        return 320 + offset // 4 if offset >= 0 and offset % 4 == 0 else None

    def crop(self):
        return self.capture(MX, MY + 55, WIDTH, HEIGHT)

    def snapshot(self):
        return (*decode(self.crop()), self.cursor(), *queue_state(CACHE, self.ready))

    def record(self, phase, tick, sample, start):
        elapsed = round(1000 * (time.monotonic() - start), 2)
        self.csv.writerow((phase, tick * 100 if tick is not None else "", *sample, elapsed))
        self.report.flush()
        print(f"{phase}: {sample}, wait {elapsed} ms", flush=True)

    def expect(self, phase, tick, source, queue, *, timeout=5, stable=.16, embedded=False):
        ident, colour = expected(tick)
        if embedded:
            colour = 7 if 132 <= tick < 137 else 0
        goal = (ident, colour, source)
        cursor = 333 + tick * 8
        start = time.monotonic()

        def matches(value):
            if queue == "idle" and value[5] in ("publishing", "ready"):
                raise AssertionError(f"{phase} published an unexpected proxy")
            return value[:3] == goal and value[4:6] == (cursor, queue)

        label = f"{phase} expected {goal} x={cursor} {queue}"
        sample = wait_for(label, self.snapshot, matches, timeout=timeout, stable=stable)
        self.record(phase, tick, sample, start)

    def go(self, phase, keys, tick, source="proxy", queue="ready"):
        self.tap(keys)
        self.expect(phase, tick, source, queue)

    def open(self, tick, state):
        self.editor()
        self.move(1355, 678)
        self.key("Control_L+Alt_L+End")

        wait_for("empty monitor", lambda: empty_screen(self.crop()), bool, stable=.35)
        self.click(MX + 600, MY + 388)  # Открыть сохранённые файлы
        self.expect("restore-original", tick, "original", state)
        self.editor()

    def cancel(self, tick):
        start = time.monotonic()
        self.toggle()
        first = None

        def growing(value):
            nonlocal first
            if value[5] in ("publishing", "ready"):
                raise AssertionError("Cancellation window missed: publication preceded cancellation")
            if value[5] == "writing" and value[6] > 0:
                if first is None:
                    first = value[6]
                    self.record("partial", tick, value, start)
                if value[6] > first and value[:3] == (*expected(tick), "original") and value[4] == 333 + tick * 8:
                    return True
            return False

        sample = wait_for("growing partial file with original visible", self.snapshot, growing,
                          timeout=8, stable=0, interval=.004)
        self.toggle()
        self.record("cancel-writing", tick, sample, start)
        self.expect("cancelled", tick, "original", "idle", stable=.4)
        self.editor()

    def switch_captions(self, embedded):
        # GtkComboBox consumes one row per wheel detent. The intermediate
        # row is the unselected external document.
        self.move(MX + 130, MY + 450)
        for _ in range(2):
            for down in (1, 0):
                self.xt.XTestFakeButtonEvent(self.d, 5 if embedded else 4, down, 0)
            self.x.XFlush(self.d)
            time.sleep(.045)
        self.move(860, 678)
        self.expect("embedded-srt" if embedded else "project-ass", 132, "proxy", "ready", embedded=embedded)

    def playback(self):
        # Continuous transport, not a latency benchmark. Video can lag the
        # cursor by a few UI ticks. At rest expect() requires exact equality.
        start = time.monotonic()
        seen = []

        def moving(value):
            ident, mask, mode, _, cursor, state, _ = value
            if mode != "proxy" or state != "ready":
                raise AssertionError(f"Lost proxy during playback: {value}")
            if cursor is None or not 52 <= ident <= 65 or mask != 0:
                return False
            onset = 333 + (50 + 2 * (ident - 31)) * 8
            if abs(cursor - onset) <= 32 and (not seen or ident > seen[-1]):
                seen.append(ident)
                self.record("rolling", None, value, start)
            return len(seen) >= 3

        self.tap("space")
        try:
            wait_for("three advancing proxy frames", self.snapshot, moving,
                     timeout=3.5, stable=0, interval=.025)
        finally:
            self.tap("space")
        time.sleep(.25)

    def quit(self, tick):
        self.click(MX + 670, MY + 515)
        wait_for("monitor close", lambda: decode(self.crop())[0], lambda i: i is None)
        self.editor()
        self.key("Control_L+q")
        if self.proc.wait(timeout=15) != 0 or saved_state() != tick * 4800:
            raise AssertionError(f"Wrong exit or persisted playhead at tick {tick}")

    def first_run(self):
        self.open(0, "idle")
        self.go("original-offset", "Alt_L+Page_Down", 23, "original", "idle")
        self.cancel(23)
        self.go("after-cancel", "Alt_L+Left", 22, "original", "idle")
        self.toggle()
        self.expect("publish-on-pause", 22, "proxy", "ready", timeout=20)
        verify_index(self.ready, MOVIE, FRAMES * LOOPS)
        initial = identity(self.ready)
        self.editor()
        for tick in (23, 24, 25, 26):
            self.go("held-frame", "Alt_L+Right", tick)
        self.go("project-next", "Control_L+Alt_L+Page_Down", 50)
        for tick in (51, 52):
            self.go("vfr-step", "Alt_L+Right", tick)
        self.go("track-next", "Alt_L+Page_Down", 87)
        self.playback()
        self.go("after-stop", "Alt_L+Page_Down", 132)
        self.go("track-prev", "Alt_L+Page_Up", 87)
        self.go("track-prev", "Alt_L+Page_Up", 23)
        self.tap("Alt_L+Page_Down")
        self.go("burst-last", "Alt_L+Page_Down", 132)
        self.toggle()
        self.expect("disabled", 132, "original", "ready")
        self.toggle()
        self.expect("enabled-again", 132, "proxy", "ready")
        self.switch_captions(True)
        self.switch_captions(False)
        self.quit(132)
        if identity(self.ready) != initial:
            raise AssertionError("Re-enable rewrote the cached movie")
        return initial

    def second_run(self, initial):
        wait_for("restarted editor", self.cursor, lambda x: x == 333 + 132 * 8, timeout=20, stable=.55)
        self.open(132, "ready")
        self.toggle()
        self.expect("reopened-hit", 132, "proxy", "ready")
        if identity(self.ready) != initial:
            raise AssertionError("Restart rewrote the cached movie")
        # Invalidate the open cache on pause. The proxy checkbox stays on.
        self.ready.rename(Path("/test/held-out.proxy"))
        self.expect("live-fallback", 132, "original", "idle")
        self.editor()
        self.go("original-seek", "Alt_L+Page_Up", 87, "original", "idle")
        self.quit(87)
        if queue_state(CACHE, self.ready) != ("idle", 0):
            raise AssertionError("Unexpected retry after invalidation")


def exercise(proc, x, xt, d, key):
    isolated()
    with open("proxy.csv", "x", newline="") as report:
        screen = Screen(proc, x, xt, d, key, report)
        initial = screen.first_run()
        # Launch exactly the same installed binary inside the same bwrap,
        # preserving only this test's project, profile and cache.
        with open("proxy-reopen.log", "xb") as log:
            reopened = subprocess.Popen(proc.args, stdout=log, stderr=log)
            try:
                screen.proc = reopened
                screen.second_run(initial)
            finally:
                if reopened.poll() is None:
                    reopened.terminate()
                    try:
                        reopened.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        reopened.kill()
                        reopened.wait(timeout=3)
    print("PASS  GUI proxy cancellation, VFR, ASS/SRT, transport, restart, reuse and live fallback")


if __name__ == "__main__":
    from test_gui import run_isolated
    root = Path(__file__).resolve().parents[2]
    default = root / "local/Studio" if (root / "local/Studio/start.sh").exists() else root.parent / "Studio"
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--keep", type=Path, help="New directory for an isolated project and logs")
    parser.add_argument("studio", type=Path, default=default, nargs="?")
    args = parser.parse_args()
    if args.keep:
        args.keep.mkdir(mode=0o700)
        run_isolated(args.studio.resolve(), args.keep.resolve(), Path(__file__).resolve(), timeout=145)
    else:
        with tempfile.TemporaryDirectory() as folder:
            run_isolated(args.studio.resolve(), Path(folder), Path(__file__).resolve(), timeout=145)
