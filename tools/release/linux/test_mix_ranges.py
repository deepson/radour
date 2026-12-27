# SPDX-License-Identifier: GPL-3.0-or-later
"""MIX / METER-02. Sparse playlists, a full print and a branched mix must agree."""

import argparse
from collections import defaultdict
import hashlib
import json
import math
from pathlib import Path
import resource
import shutil
import struct
import tempfile
import time
import wave
import xml.etree.ElementTree as ET

from test_delivery_roundtrip import Run, expect
from test_mix_delivery import IDS, RATE, TICK, project


PAGE = 4096
HOP = RATE//10
START = 5*PAGE + 137  # independent seek after the last automation node
MIB = 1024**2
ZERO = (0., 0.)


def windows(length):
    middle = length//(2*HOP)*HOP
    return [(PAGE-1, 3*RATE+HOP+3), (middle-1, middle+4*HOP+2),
            (length-RATE-433, length)]


def impulses(first, last, segment):
    """Sparse s16 pairs for two tracks, with both digital and very quiet gaps."""
    step = (113, 251, 131)[segment]
    for j, at in enumerate(range(first, last-80, step)):
        if segment == 0 and 39000 <= at < 66500:
            continue  # these zeros are *inside* a region
        if segment == 1:
            yield at, (3, -1, 0, 1)  # real signal below the usual gates
        else:
            sign = 1 if j % 3 else -1
            x, y = 1293+j % 41, -617-j % 59
            u, v = (0 if j % 4 == 2 else 5100*sign), (0 if j % 4 == 3 else -8301*sign)
            yield at, (x, y, u, v)
    if segment == 0:
        yield PAGE, (0, 23000, 8000, 4900)
        yield HOP-1, (-7000, 2000, -18000, 0)
        yield HOP, (521, 16302, 0, 10722)
    if segment == 2:
        # Last 17-frame page, then two adjacent high samples at EOF. The
        # interpolator must flush without adding frames to the level windows.
        yield last-17, (-2244, 192, 1234, 2531)
        yield last-2, (0, 9000, 0, 29000)
        yield last-1, (0, 10000, 0, 30000)


def region(playlist, number, begin, end, offset, sources):
    ET.SubElement(playlist, "Region", id=str(number), name=f"take {number}", type="audio",
                  channels="2", length=f"a{(end-begin)*TICK}@a{(START+begin)*TICK}",
                  start=f"a{offset*TICK}", **{"source-0": sources[0], "source-1": sources[1],
                                            "fade-in-active": "0", "fade-out-active": "0"})


def session(root, spans):
    """Reuse the actual MIX controls, buses, crossed ports and dry branches."""
    path, _ = project(root)
    tree = ET.parse(path)
    sources = {}
    for track in ("A", "B"):
        playlist = tree.find(f"./Playlists/Playlist[@id='{IDS[track]+100}']")
        old = playlist.find("Region")
        sources[track] = old.get("source-0"), old.get("source-1")
        playlist.remove(old)
    events = {}
    payload = {name: bytearray() for name in sources}
    for number, (begin, end) in enumerate(spans):
        offset = len(payload["A"])//4
        for j, name in enumerate(sources):
            playlist = tree.find(f"./Playlists/Playlist[@id='{IDS[name]+100}']")
            region(playlist, 600+2*number+j, begin, end, offset, sources[name])
            payload[name].extend(bytes(4*(end-begin)))
        for at, (x, y, u, v) in impulses(begin, end, number):
            assert begin <= at < end and START+at not in events
            pos = (offset+at-begin)*4
            struct.pack_into("<hh", payload["A"], pos, x, y)
            struct.pack_into("<hh", payload["B"], pos, u, v)
            # Collapse the entire graph at its post-seek static gains. Both
            # integer numerators are small enough to be exact even in f32.
            events[START+at] = ((-y-24*v)/2**22, (-x+12*u)/2**22)
        # Keep a guard frame between takes to detect accidental concatenation.
        for data in payload.values():
            data.extend(struct.pack("<hh", 31781, -31781))
    for name in sources:
        sound = path.parent/"interchange"/path.stem/"audiofiles"/f"Источник {name}.wav"
        with wave.open(str(sound), "wb") as stream:
            stream.setparams((2, 2, RATE, 0, "NONE", "not compressed"))
            stream.writeframes(payload[name])
    tree.write(path, encoding="utf-8")
    return path, dict(sorted(events.items()))


def replay(root, spans, frames):
    """Two placements of ONE exported file, with and without empty pages."""
    folder = root/"Print"
    media = folder/"interchange/Print/audiofiles"
    media.mkdir(parents=True)
    file = folder/"Print.ardour"
    xml = ET.fromstring(f"""<Session name="Print" version="7003" sample-rate="{RATE}">
      <Config/><TempoMap superclocks-per-second="282240000"/>
      <Sources><Source id="a" name="Master.wav" type="audio" channel="0"/>
      <Source id="b" name="Master.wav" type="audio" channel="1"/></Sources>
      <Routes/><Playlists/></Session>""")
    for number, (name, pieces) in enumerate((("whole", [(0, frames)]), ("sparse", spans))):
        playlist_id = str(100+number)
        route = ET.SubElement(xml.find("Routes"), "Route", id=name, name=name,
                              **{"audio-playlist": playlist_id})
        ET.SubElement(route, "PresentationInfo", order=str(number+1), flags="AudioTrack")
        playlist = ET.SubElement(xml.find("Playlists"), "Playlist", id=playlist_id, type="audio")
        for idx, (begin, end) in enumerate(pieces):
            region(playlist, 1000+100*number+idx, begin, end, begin, ("a", "b"))
    ET.ElementTree(xml).write(file, encoding="utf-8")
    return file, media/"Master.wav"


def verify_wave(path, events, frames):
    """Scan all bytes in 32 KiB pages. No second long PCM or decoded list."""
    size = path.stat().st_size
    by_page = defaultdict(list)
    for position, pair in events.items():
        page, offset = divmod(position-START, PAGE)
        by_page[page].append((offset, pair))
    digest = hashlib.sha256()
    seen = set()
    with path.open("rb") as stream:
        assert struct.unpack("<4sI4s", stream.read(12)) == (b"RIFF", size-8, b"WAVE")
        while stream.tell() < size:
            tag, count = struct.unpack("<4sI", stream.read(8))
            end = stream.tell()+count+(count & 1)
            assert end <= size and tag not in seen
            seen.add(tag)
            if tag == b"fmt ":
                assert count >= 16
                assert struct.unpack("<HHIIHH", stream.read(16)) == (3, 2, RATE, 8*RATE, 8, 32)
            elif tag == b"bext":
                assert count >= 602 and struct.unpack_from("<Q", stream.read(346), 338)[0] == START
            elif tag == b"data":
                assert count == frames*8
                for page, first in enumerate(range(0, frames, PAGE)):
                    expected = bytearray(min(PAGE, frames-first)*8)
                    for i, pair in by_page.get(page, ()):
                        struct.pack_into("<ff", expected, 8*i, *pair)
                    block = stream.read(len(expected))
                    if block != expected:
                        offset = next(i for i, (x, y) in enumerate(zip(block, expected, strict=True))
                                      if x != y)
                        raise AssertionError(f"PCM mismatch at {START+first+offset//8}, channel {offset%8//4}")
                    digest.update(block)
            stream.seek(end)
    assert {b"data", b"fmt ", b"bext"} <= seen
    return digest.hexdigest()


def decibels(amplitude):
    return 20*math.log10(amplitude) if amplitude else None


def loudness(power):
    return -0.691 + 10*math.log10(power) if power else None


def close(label, actual, expected):
    if actual == expected:
        return
    assert (actual is not None and expected is not None and
            math.isclose(actual, expected, abs_tol=2e-7, rel_tol=0)), (label, actual, expected)


def sample_peak(events):
    # dict order is time order. Ties belong to the earliest channel and frame.
    value, frame, channel = max(((abs(x), at, ch) for at, pair in events.items()
                                  for ch, x in enumerate(pair)),
                                 key=lambda entry: entry[0], default=(0., None, None))
    return dict(sample_peak_dbfs=decibels(value), peak_frame=frame, peak_channel=channel,
                full_scale_samples=0)


def true_peak(events):
    """Direct sparse convolution, including interpolation beyond the last frame."""
    peak = max((abs(x) for pair in events.values() for x in pair), default=0.)
    # Only nearby impulses can contribute to one interpolated sample.
    clusters = []
    for frame, pair in events.items():
        if not clusters or frame-clusters[-1][-1][0] >= 64:
            clusters.append([])
        clusters[-1].append((frame, pair))
    for phase in (.25, .5, .75):
        offsets = [math.pi*(i-31-phase) for i in range(64)]
        taps = [math.sin(x)/x*(.42+.5*math.cos(x/32)+.08*math.cos(x/16)) for x in offsets]
        total = math.fsum(taps)
        for group in clusters:
            start = group[0][0]
            for ch in (0, 1):
                out = [0.]*(group[-1][0]-start+64)
                for frame, pair in group:
                    for i, tap in enumerate(taps):
                        out[frame-start+i] += pair[ch]*tap
                peak = max(peak, max(map(abs, out))/total)
    return decibels(peak)


class KFilter:
    """Direct form I with the 48 kHz coefficients in BS.1770-4 Annex 1."""
    x1 = x2 = s1 = s2 = y1 = y2 = 0.

    def apply(self, x):
        shelf = (1.53512485958697*x - 2.69169618940638*self.x1 + 1.19839281085285*self.x2
                 + 1.69065929318241*self.s1 - .73248077421585*self.s2)
        y = shelf - 2*self.s1 + self.s2 + 1.99004745483398*self.y1 - .99007225036621*self.y2
        self.x2, self.x1 = self.x1, x
        self.s2, self.s1 = self.s1, shelf
        self.y2, self.y1 = self.y1, y
        return y


def powers(cells):
    """One energy per complete 100 ms hop. Discard only sub-audible filter state."""
    left, right = KFilter(), KFilter()
    last = -11
    for i, cell in enumerate(cells):
        if cell:
            last = i
        if i-last > 10:
            if i-last == 11:
                left, right = KFilter(), KFilter()
            yield 0.
            continue
        energy = 0.
        for offset in range(HOP):
            x, y = cell.get(offset, ZERO)
            l, r = left.apply(x), right.apply(y)
            energy += l*l+r*r
        yield energy/HOP


def gated(values, ratio):
    passed = [p for p in values if p and loudness(p) > -70]
    if not passed:
        return []
    threshold = math.fsum(passed)/len(passed)*ratio
    return sorted(p for p in passed if p > threshold)


def levels(events, start, end):
    """Independent sample/true peaks, per-hop M/S and gated integrated/LRA."""
    frames = end-start
    cells = [{} for _ in range((frames+HOP-1)//HOP)]
    for at, pair in events.items():
        i, offset = divmod(at-start, HOP)
        cells[i][offset] = pair
    energy = list(powers(cells[:frames//HOP]))
    rows = []
    history = {4: [], 30: []}
    for i, cell in enumerate(cells):
        begin = start+i*HOP
        partial = end-begin < HOP
        point = sample_peak({begin+offset: pair for offset, pair in cell.items()})
        point.update(start=begin, end=min(end, begin+HOP), partial=partial)
        for width, field in ((4, "momentary_lufs"), (30, "short_term_lufs")):
            point[field] = None
            if partial or i+1 < width:
                continue
            window = slice(i+1-width, i+1)
            mean = math.fsum(energy[window])/width
            history[width].append(mean)
            if any(cells[window]):
                point[field] = loudness(mean)
        rows.append(point)
    m, s = history[4], history[30]
    integrated = gated(m, .1)
    short = gated(s, .01)

    def percentile(q):
        return short[max(0, math.floor(q*len(short)+.5)-1)]

    peak = sample_peak(events)
    report = dict(rate=RATE, frames=frames, channels=2,
                  sample_peak_dbfs=peak["sample_peak_dbfs"], true_peak_dbtp=true_peak(events),
                  momentary_lufs=loudness(m[-1]) if m else None,
                  short_term_lufs=loudness(s[-1]) if s else None,
                  max_momentary_lufs=loudness(max(m, default=0.)),
                  max_short_term_lufs=loudness(max(s, default=0.)),
                  integrated_lufs=loudness(math.fsum(integrated)/len(integrated)) if integrated else None,
                  range_lu=10*math.log10(percentile(.95)/percentile(.1)) if short else None)
    return report, dict(peak, points=len(rows)), rows


def compare(label, actual, expected):
    for key, value in expected.items():
        if isinstance(value, float):
            close((label, key), actual[key], value)
        else:
            assert actual[key] == value, (label, key, actual[key], value)


def inventory(root):
    # The long PCM is streamed separately. Keep only metadata in this guard.
    return {p: (s.st_ino, s.st_mode, None if p.is_dir() else (s.st_size, s.st_ctime_ns))
            for p in root.rglob("*") for s in (p.lstat(),)}


def invoke(run, *args, new=None, refuse=False, timed=False):
    before = inventory(run.root)
    begin = time.monotonic()
    result = run.process(run.launcher, *args, codes=(1,) if refuse else (0,))
    elapsed = time.monotonic()-begin
    after = inventory(run.root)
    if new:
        assert new not in before and new in after and new.is_file() and not new.is_symlink()
        del after[new]
    assert before == after, f"unexpected write in {args[0]}"
    if refuse:
        assert not result.stdout and result.stderr.startswith(b"Radour:"), result
        run.rejections += 1
        return None
    assert result.stdout and not result.stderr, result
    if timed:
        print(f"  {args[0]} {args[2]} profile={'--profile' in args} {elapsed:.3f}s")
    return result.stdout


def measure(run, mix, printed, events, label, start, end):
    selected = {t: pair for t, pair in events.items() if start <= t < end}
    expected, profile, rows = levels(selected, start, end)
    signal = [min(selected), max(selected)+1] if selected else None
    reference = fingerprint = None
    master = IDS["Master"]
    for cmd, session_file, route, with_profile in (
        ("--analyze-mix", mix, master, True),
        ("--analyze-mix", mix, master, False),
        ("--analyze-playlist", printed, "whole", False),
        ("--analyze-playlist", printed, "sparse", True),
        ("--analyze-playlist", printed, "sparse", False),
    ):
        path = run.root / f"{label}-{route}.jsonl" if with_profile else None
        options = ("--profile", path) if path else ()
        raw = invoke(run, cmd, session_file, route, "--range", start, end, "--edges", "strict",
                     "--threshold-dbfs", -320, *options, new=path, timed=label == "long")
        report = json.loads(raw)
        expect(report, start=start, end=end)
        if cmd == "--analyze-mix":
            expect(report, point="mix", bus=str(route))
        else:
            expect(report, point="playlist", track=route)
        expect(report["edges"], signal_range=signal, keep_range=signal)
        compare((label, route), report["levels"], expected)
        observed = report["levels"], report["edges"]
        if reference is None:
            reference = observed
        assert observed == reference, (label, route, observed, reference)
        if route == "sparse" and not with_profile:
            bare = json.loads(invoke(run, cmd, session_file, route, "--range", start, end))
            expect(bare, start=start, end=end, point="playlist", track=route, levels=reference[0])
            assert "edges" not in bare and "profile" not in bare
        if not path:
            assert "profile" not in report
            continue
        compare((label, route), report["profile"], profile)
        digest = hashlib.sha256()
        with path.open(encoding="utf-8") as stream:
            for i, (line, point) in enumerate(zip(stream, rows, strict=True)):
                observed = json.loads(line)
                compare((label, route, i), observed, point)
                digest.update(json.dumps(observed, sort_keys=True).encode())
        signature = report["profile"], digest.hexdigest()
        if fingerprint is None:
            fingerprint = signature
        assert signature == fingerprint, (label, route, signature, fingerprint)
    if label in ("long", "trailing", "quiet"):
        check_voice(run, printed, selected, start, end, reference[0])
    print(f"PASS {label} [{start}, {end}) {len(rows)} intervals, "
          f"LUFS-I={expected['integrated_lufs']} true_peak={expected['true_peak_dbtp']}")
    return len(rows)


def check_voice(run, printed, selected, start, end, levels):
    # Every loud group in these spans has impulses closer than the 3 ms
    # hold. The middle train is entirely below the -60 dBFS voice threshold.
    active = [at for at, pair in selected.items() if max(map(abs, pair)) > .001]
    signal = [min(active), max(active)+1] if active else None
    keep = [max(start, signal[0]-RATE//50), min(end, signal[1]+RATE//4)] if active else None
    options = ("--range", start, end, "--edges", "voice")
    voice = [json.loads(invoke(run, "--analyze-playlist", printed, route, *options))
             for route in ("whole", "sparse")]
    expect(voice[0]["edges"], signal_range=signal, keep_range=keep)
    for result in voice:
        expect(result, start=start, end=end, levels=levels, edges=voice[0]["edges"])


def errors(run, mix, printed, end):
    for cmd, path, route in (("--analyze-mix", mix, IDS["Master"]),
                             ("--analyze-playlist", printed, "sparse")):
        for first, last in ((end, end), (START, START-1), (-1, 1)):
            invoke(run, cmd, path, route, "--range", first, last, "--profile", run.root/"bad.jsonl",
                   refuse=True)
    # Force the last sparse region to read beyond EOF after a long empty span.
    tree = ET.parse(printed)
    last = tree.findall("./Playlists/Playlist[@id='101']/Region")[-1]
    length, position = last.get("length").split("@")
    last.set("length", f"a{int(length[1:])+TICK}@{position}")
    bad = printed.with_name("Short.ardour")
    tree.write(bad, encoding="utf-8")
    for option in ((), ("--profile", run.root/"short.jsonl")):
        invoke(run, "--analyze-playlist", bad, "sparse", "--range", START, end+1, *option, refuse=True)
    invoke(run, "--render-playlist", bad, "sparse", "--out", run.root/"short.wav",
           "--range", START, end+1, refuse=True)
    print(f"PASS {run.rejections} refusals without publication")


def check_range_set(run, frames):
    spans = windows(frames)
    mix, events = session(run.root, spans)
    printed, wav = replay(run.root, spans, frames)
    end = START+frames
    master = IDS["Master"]
    invoke(run, "--render-mix", mix, master, "--out", wav, "--range", START, end,
           "--format", "f32", "--bwf", new=wav, timed=True)
    checksum = verify_wave(wav, events, frames)
    print(f"PASS {2*frames} exact f32 values, PCM SHA256 {checksum}")
    total = 0
    stop = START+spans[0][1]
    for label, first, last in (
        ("long", START, end),
        ("trailing", START, START+spans[2][0]),
        ("silence", START+4*RATE+1, START+8*RATE+HOP),
        # Windows of digital zeros can still contain the filter tail. The
        # meter retains that energy, the profile suppresses silent hops.
        ("decay-m", stop-4*HOP, stop+4*HOP+1),
        ("decay-s", stop-4*HOP, stop+30*HOP+1),
        ("quiet", START+spans[1][0], START+spans[1][1]),
        ("cross", START+PAGE-1, START+HOP+1),
        ("partial", end-PAGE-1, end),
        ("one", end-1, end),
    ):
        total += measure(run, mix, printed, events, label, first, last)

    errors(run, mix, printed, end)
    allocated = sum(p.stat().st_blocks*512 for p in run.root.rglob("*"))
    print(f"PASS {total} intervals per profile path, {frames/RATE:.3f} s, "
          f"files on disk {allocated/MIB:.2f} MiB, "
          f"max RSS Python {resource.getrusage(resource.RUSAGE_SELF).ru_maxrss/1024:.2f} MiB, "
          f"max RSS child {resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss/1024:.2f} MiB")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("launcher", type=Path, help="GPUI/start.sh or a prepared CLI executable")
    parser.add_argument("--quick", action="store_true", help="about 24 seconds instead of 180")
    args = parser.parse_args()
    if not __debug__:
        parser.error("checks require Python without -O")
    launcher = args.launcher.resolve(strict=True)
    frames = (24 if args.quick else 180)*RATE//PAGE*PAGE+17
    with tempfile.TemporaryDirectory(prefix="radour-ranges-") as folder:
        root = Path(folder).resolve()
        if shutil.disk_usage(root).free < frames*8+16*MIB:
            raise OSError("insufficient free space for the temporary mix and profiles")
        check_range_set(Run(launcher, root), frames)


if __name__ == "__main__":
    main()
