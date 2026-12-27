# SPDX-License-Identifier: GPL-3.0-or-later
"""Offline acceptance of an installed Linux kit. Pass its GPUI/start.sh as argv[1]."""

import argparse
import csv
import hashlib
import json
import math
from pathlib import Path
import re
import struct
import subprocess
import tempfile
import wave


def expect(item, **fields):
    for key, value in fields.items():
        if item[key] != value:
            raise AssertionError(f"{key}: expected {value!r}, found {item[key]!r}")


def snapshot(root):
    """Include hidden staging files, empty directories and identical replacements."""
    result = {}
    for path in root.rglob("*"):
        info = path.lstat()
        if path.is_symlink():
            content = path.readlink()
        elif path.is_file():
            content = (info.st_mtime_ns, info.st_ctime_ns, hashlib.sha256(path.read_bytes()).digest())
        else:
            content = None
        result[path] = (info.st_ino, info.st_mode, content)
    return result


class Run:
    def __init__(self, launcher, root):
        self.launcher = launcher
        self.root = root
        self.env = dict(PATH="/usr/bin:/bin", HOME=str(root), TMPDIR=str(root),
                        LC_ALL="C.UTF-8", XDG_RUNTIME_DIR=str(root))
        self.rejections = 0

    def process(self, *args, codes=(0,)):
        result = subprocess.run(list(map(str, args)), cwd=self.root, env=self.env, timeout=30,
                                stdin=subprocess.DEVNULL, capture_output=True)
        if result.returncode not in codes:
            raise AssertionError(f"{args} exited {result.returncode}: {result.stderr[-1200:]!r}")
        return result

    def client(self, *args, new=None, codes=(0,)):
        before = snapshot(self.root)
        result = self.process(self.launcher, *args, codes=codes)
        after = snapshot(self.root)
        if not result.returncode and new is not None:
            assert new not in before and new in after and not new.is_symlink(), new
            after = {p: v for p, v in after.items() if p != new and new not in p.parents}
        if before != after:
            changed = [p for p in before.keys() | after.keys() if before.get(p) != after.get(p)]
            raise AssertionError(f"{args}: unexpected changes {changed}")
        if result.returncode:
            assert result.stderr.startswith(b"Radour:") and not result.stdout, args
            self.rejections += 1
            return
        report = json.loads(result.stdout)
        assert isinstance(report, dict), args
        return report

    def ffmpeg(self, *args, level="error"):
        return self.process("ffmpeg", "-hide_banner", "-nostdin", "-n", "-loglevel", level,
                            "-xerror", "-filter_threads", 1, "-threads", 1, *args)


def wav_data(path, rate, bits, frames, stamp=None):
    """Parse RIFF independently, respecting chunk lengths and alignment."""
    raw = path.read_bytes()
    assert struct.unpack_from("<4sI4s", raw) == (b"RIFF", len(raw) - 8, b"WAVE"), path
    chunks = {}
    pos = 12
    while pos < len(raw):
        name, size = struct.unpack_from("<4sI", raw, pos)
        pos += 8
        assert name not in chunks and pos + size <= len(raw), (path, name, size)
        chunks[name] = raw[pos:pos + size]
        pos += size + (size & 1)
    assert pos == len(raw)
    stride = bits // 8 * 2
    fmt = struct.unpack_from("<HHIIHH", chunks[b"fmt "])
    assert fmt == (3 if bits == 32 else 1, 2, rate, rate * stride, stride, bits), fmt
    assert len(chunks[b"data"]) == frames * stride, (path, frames)
    if stamp is None:
        assert b"bext" not in chunks
    else:
        assert len(chunks[b"bext"]) >= 602
        assert struct.unpack_from("<Q", chunks[b"bext"], 338)[0] == stamp, path
    return chunks[b"data"]


def fixture(root, rate, origin):
    """One region far from zero, a right-only click and an internal pause."""
    name = f"Проба {rate}"
    folder = root / name
    media = folder / "interchange" / name / "audiofiles"
    media.mkdir(parents=True)
    # At 44.1 kHz, the retained range converts to 54969.25 Opus frames (round down).
    first, end = rate // 10, rate * 11 // 10 + 9
    frames = end + rate // 8
    pcm = [0] * (2 * frames)
    pcm[2 * 17 + 1] = -128
    left, right = (997, 1801) if rate == 44100 else (1601, 1201)
    for i in range(first, end):
        t = i - first
        if rate * 2 // 5 <= t < rate // 2:
            continue
        pcm[2 * i] = round(6300 * math.cos(math.tau * left * t / rate))
        pcm[2 * i + 1] = round(3900 * math.sin(math.tau * right * t / rate))
    pcm[2 * (end - 1):2 * end] = [0, -1800]
    with wave.open(str(media / "tone.wav"), "wb") as wav:
        wav.setparams((2, 2, rate, 0, "NONE", "not compressed"))
        wav.writeframes(struct.pack(f"<{len(pcm)}h", *pcm))
    unit = 282240000 // rate
    session = folder / f"{name}.ardour"
    session.write_text(f"""<Session version="7003" name="{name}" sample-rate="{rate}">
<Config/><TempoMap superclocks-per-second="282240000"/>
<Sources><Source id="a" name="tone.wav" channel="0" type="audio"/>
<Source id="b" name="tone.wav" channel="1" type="audio"/></Sources>
<Routes><Route name="Тест" id="r" audio-playlist="pl">
<PresentationInfo order="1" flags="AudioTrack"/></Route></Routes>
<Playlists><Playlist id="pl">
<Region name="AB" id="1" type="audio" channels="2" source-0="a" source-1="b"
 length="a{frames * unit}@a{origin * unit}" start="a0" fade-in-active="0" fade-out-active="0"/>
</Playlist></Playlists></Session>""", encoding="utf-8")
    return session, pcm, first, end


def check_edges(run, session, rate, origin, frames, first, end):
    analyze = ("--analyze-playlist", session, "r", "--range", origin, origin + frames, "--edges")
    strict = run.client(*analyze, "strict")
    expect(strict["edges"], signal_range=[origin + 17, origin + end],
           keep_range=[origin + 17, origin + end])
    louder = run.client(*analyze, "strict", "--threshold-dbfs", -40)
    expect(louder["edges"], signal_range=[origin + first, origin + end])
    voice = run.client(*analyze, "voice")
    keep = first - rate // 50
    expect(voice["edges"], signal_range=[origin + first, origin + end],
           keep_range=[origin + keep, origin + frames])
    report = voice["edges"]["report"]
    expect(report, status="signal", signal_start=first, signal_end=end, ignored_active_frames=1)
    expect(report["plan"], source_start=keep, source_end=frames, kept_frames=frames - keep,
           tail_missing=rate // 4 - (frames - end))
    assert strict["levels"] == voice["levels"] == louder["levels"]
    quiet = run.client("--analyze-playlist", session, "r", "--range", origin + frames,
                       origin + frames + rate, "--edges", "voice")
    expect(quiet["edges"], signal_range=None, keep_range=None)
    expect(quiet["edges"]["report"], status="silence", plan=None)
    expect(quiet["levels"], integrated_lufs=None)
    return voice["edges"]["keep_range"]


def measure(run, path):
    text = run.ffmpeg("-i", path, "-af", "ebur128=peak=true:framelog=verbose",
                      "-threads", 1, "-f", "null", "-", level="info").stderr.decode()
    summary = text.split("Summary:")[-1]
    level = re.search(r"I:\s+(-?[\d.]+) LUFS", summary)
    peak = re.search(r"Peak:\s+(-?[\d.]+) dBFS", summary)
    assert level and peak, summary
    return float(level[1]), float(peak[1])


def render(run, session, rate, span, samples, bits):
    limited = bits == 32
    target, ceiling = (-3, -9) if limited else (-21, -2)
    out = run.root / f"{rate} {bits}.wav"
    cmd = ("--render-playlist", session, "r", "--out")
    options = ("--range", *span, "--normalize", target, "--ceiling", ceiling, "--bwf",
               "--format", "f32" if limited else f"s{bits}")
    dither = () if limited else ("--tpdf-seed", 19)
    result = run.client(*cmd, out, *options, *dither, new=out)
    frames = span[1] - span[0]
    expect(result, frames=frames, saturated_samples=0, rf64=False, container="WAV")
    n = result["normalization"]
    expect(n["plan"], target_lufs=target, ceiling_dbtp=ceiling)
    expect(n["float_verification"], outcome="peak_limited" if limited else "target_met")
    expect(n, encoded_target_met=not limited)
    encoded = n["encoded"]
    expect(encoded, rate=rate, channels=2, frames=frames)
    assert encoded["true_peak_dbtp"] <= ceiling
    level, peak = measure(run, out)
    assert abs(level - encoded["integrated_lufs"]) <= 0.15, (level, encoded)
    assert abs(peak - encoded["true_peak_dbtp"]) <= 0.25, (peak, encoded)
    payload = wav_data(out, rate, bits, frames, span[0])
    gain = n["plan"]["gain_linear"]
    expected = struct.pack(f"<{len(samples)}f", *(s * gain / 32768 for s in samples))
    if limited:
        assert 0 <= n["encoded_headroom_db"] < 0.01 and level < target - 1
        assert payload == expected, "gain-only Float32 PCM changed"
    else:
        assert abs(encoded["integrated_lufs"] - target) <= 0.01
        width = bits // 8
        codes = [int.from_bytes(payload[i:i + width], "little", signed=True)
                 for i in range(0, len(payload), width)]
        scale = 1 << (bits - 1)
        raw = struct.unpack(f"<{len(samples)}f", expected)
        error = max(abs(q - s * scale) for q, s in zip(codes, raw, strict=True))
        assert 0.5 < error <= 1.5, (bits, error)  # TPDF plus rounding
        for seed in (19, 20):
            repeat = run.root / f"{rate} seed{seed}.wav"
            run.client(*cmd, repeat, *options, "--tpdf-seed", seed, new=repeat)
            same = wav_data(repeat, rate, bits, frames, span[0]) == payload
            assert same == (seed == 19), (bits, seed)
    print(f"PASS {rate} Hz/{bits} bit, BWF {span[0]}, {frames} frames, "
          f"{level:.1f} LUFS, {peak:.1f} dBTP ({n['float_verification']['outcome']})")
    run.client(*cmd, out, *options, *dither, codes=(1,))
    return out, payload


def check_stream(run, path, item, quality, bits):
    probe = json.loads(run.process("ffprobe", "-v", "error", "-read_intervals", "%+#1",
                                   "-show_packets", "-show_streams", "-show_format",
                                   "-of", "json", path).stdout)
    stream, = probe["streams"]
    packet, = probe["packets"]
    codec, rate = item["codec"], item["rate"]
    container = "ogg" if codec in ("opus", "vorbis") else codec
    expect(probe["format"], format_name=container)
    expect(stream, codec_type="audio", codec_name=codec, channels=2, sample_rate=str(rate))
    tags = {k.lower(): v for part in (stream, probe["format"])
            for k, v in part.get("tags", {}).items()}
    expect(tags, title="Radour", album=quality)
    assert "time_reference" not in tags
    size = path.stat().st_size
    frames = item["frames"]
    bps = (8 * size * rate + frames // 2) // frames
    skip = sum(s.get("skip_samples", 0) for s in packet.get("side_data_list", []))
    expect(item, bytes=size, file_bps=bps, time_base=stream["time_base"],
           start_pts=stream.get("start_pts"), duration_ts=stream["duration_ts"],
           skip_samples=skip, stream_bps=int(stream.get("bit_rate", 0)) or None,
           title="Radour", album=quality, lossless_verified=codec == "flac")
    # Older FFprobe builds include leading and trailing MP3 padding.
    ticks, scale = map(int, stream["time_base"].split("/"))
    duration = frames + (skip if codec == "opus" else 0)
    if codec == "mp3" and stream["duration_ts"] * ticks * rate != duration * scale:
        packets = json.loads(run.process("ffprobe", "-v", "error", "-select_streams", "a:0",
                                         "-show_packets", "-of", "json", path).stdout)["packets"]
        trailing = sum(s.get("discard_padding", 0) for p in packets
                       for s in p.get("side_data_list", []))
        assert skip > 0 and frames + skip + trailing == len(packets) * 1152
        duration = frames + skip + trailing
    assert stream["duration_ts"] * ticks * rate == duration * scale, stream
    if codec == "flac":
        assert int(stream["bits_per_raw_sample"]) == bits
    if codec == "mp3":
        assert int(stream["bit_rate"]) == int(item["preset"])
        assert stream["start_pts"] * ticks * rate == skip * scale
    return packet["duration"] if codec == "vorbis" else skip


def error_ratio(reference, decoded, source_rate, rate):
    """RMS error relative to signal, per channel, without fitting gain or delay."""
    errors = []
    for channel in (0, 1):
        source = reference[channel::2]
        energy = residual = 0.0
        for i, sample in enumerate(decoded[channel::2]):
            j, fraction = divmod(i * source_rate, rate)
            # Linear interpolation on the 48 kHz Opus grid for 44.1 kHz input.
            value = source[j]
            if fraction and j + 1 < len(source):
                value += (source[j + 1] - value) * fraction / rate
            energy += value * value
            residual += (value - sample) ** 2
        ratio = math.sqrt(residual / energy)
        assert ratio < 0.08, (channel, ratio)
        errors.append(ratio)
    return max(errors)


def flac_pcm(run, path):
    return run.process("flac", "-s", "-d", "-c", "--force-raw-format",
                       "--endian=little", "--sign=signed", path).stdout


def package(run, wav, payload, rate, bits, quality):
    folder = run.root / f"Набор {rate}"
    frames = len(payload) // (bits // 8 * 2)
    formats = ["mp3", "flac", "vorbis", "opus"]
    cmd = ("--encode-set", wav, "--out", folder, "--formats", ",".join(formats),
           "--quality", quality)
    result = run.client(*cmd, new=folder)
    expect(result, quality=quality, rate=rate, bits=bits, frames=frames,
           channels=2, directory_synced=True)
    names = ["render.mp3", "render.flac", "render.ogg", "render.opus"]
    assert {p.name for p in folder.iterdir()} == {*names, "report.tsv"}
    assert all(p.is_file() and not p.is_symlink() for p in folder.iterdir())
    presets = {"standard": ["192000", "5", "5", "128000"],
               "high": ["320000", "8", "8", "192000"]}[quality]
    with (folder / "report.tsv").open(encoding="utf-8", newline="") as table:
        rows = list(csv.DictReader(table, delimiter="\t"))
    reference = run.ffmpeg("-i", wav, "-threads", 1, "-f", "f32le", "-").stdout
    assert len(reference) == frames * 8
    original = struct.unpack(f"<{2 * frames}f", reference)
    for codec, name, preset, item, row in zip(formats, names, presets, result["outputs"],
                                              rows, strict=True):
        path = folder / name
        hz = 48000 if codec == "opus" else rate
        count = (frames * hz + rate // 2) // rate
        expect(item, filename=name, preset=preset, codec=codec, rate=hz, channels=2, frames=count)
        fields = dict(item, quality=quality, input_hz=rate, input_bits=bits, input_frames=frames)
        for key, alias in [("filename", "file"), ("frames", "decoded_frames"), ("rate", "hz")]:
            fields[alias] = fields.pop(key)
        fields["lossless_verified"] = str(fields["lossless_verified"]).lower()
        assert row == {k: "" if v is None else str(v) for k, v in fields.items()}, row
        delay = check_stream(run, path, item, quality, bits)
        if codec == "flac":
            assert flac_pcm(run, path) == payload, "FLAC differs from integer BWF payload"
            decoded = reference
            detail = "exact PCM"
        else:
            decoded = run.ffmpeg("-i", path, "-threads", 1, "-f", "f32le", "-").stdout
            assert len(decoded) == count * 8, (codec, len(decoded), count)
            actual = struct.unpack(f"<{2 * count}f", decoded)
            ratio = error_ratio(original, actual, rate, hz)
            detail = f"max relative RMS error {ratio:.2%}"
        # Feed the shipped files back through the installed stream importer.
        extracted = run.root / f"{rate} {codec}.wav"
        stats = run.client("--extract-stream", path, 0, "--out", extracted, new=extracted)
        expect(stats, frames=count, bytes=extracted.stat().st_size, directory_synced=True,
               skip_samples=delay)
        expect(stats["stream"], codec=codec, rate=hz, channels=2, index=0,
               decoder="mp3float" if codec == "mp3" else codec)
        assert wav_data(extracted, hz, 32, count) == decoded, (codec, "re-import")
        print(f"PASS {quality} {codec}, {hz} Hz, {count} frames, {detail}")
    run.client(*cmd, codes=(1,))
    return folder / "render.flac", reference


def check_movie(run, first, second):
    movie = run.root / "Две дорожки.mkv"
    captions = run.root / "cue.srt"
    captions.write_text("1\n00:00:00,100 --> 00:00:00,300\nAB\n\n", encoding="utf-8")
    run.ffmpeg("-f", "lavfi", "-i", "color=black:s=32x32:r=5:d=1.6",
               "-i", first[0], "-i", captions, "-itsoffset", "0.125", "-i", second[0],
               "-map", "0:v", "-map", "1:a", "-map", "2:s", "-map", "3:a",
               "-c:v", "ffv1", "-threads:v", 1, "-c:s", "srt", "-c:a", "copy",
               "-metadata:s:a:0", "language=eng", "-metadata:s:a:0", "title=A",
               "-metadata:s:a:1", "language=rus", "-metadata:s:a:1", "title=Дубль Б",
               "-disposition:a:0", "default", "-disposition:a:1", 0, movie)
    listing = run.client("--audio-streams", movie)
    assert "matroska" in listing["container"].split(",")
    a, b = listing["streams"]
    expect(a, index=1, title="A", language="eng", is_default=True, channels=2,
           codec="flac", rate=44100, start_frames=0)
    expect(b, index=3, title="Дубль Б", language="rus", is_default=False, channels=2,
           codec="flac", rate=48000, start_frames=6000)
    out = run.root / "Дубль Б.wav"
    extract = ("--extract-stream", movie, 3, "--out", out)
    report = run.client(*extract, new=out)
    frames = len(second[1]) // 8
    expect(report, stream=b, frames=frames, bytes=out.stat().st_size,
           skip_samples=0, directory_synced=True)
    assert wav_data(out, 48000, 32, frames) == second[1]
    run.client(*extract, codes=(1,))
    for index in (0, 2, 4):
        run.client("--extract-stream", movie, index, "--out", run.root / "bad.wav", codes=(1,))
    broken = run.root / "broken.mkv"
    data = movie.read_bytes()
    broken.write_bytes(data[:len(data) // 2])
    run.client("--extract-stream", broken, 3, "--out", run.root / "broken.wav", codes=(1,))
    print(f"PASS MKV stream 3, start +6000, {frames} frames, exact Float32 PCM")


def refusals(run, session, origin, frames, rate, integer, floating):
    new = run.root / "refused.wav"
    render = ("--render-playlist", session, "r", "--out", new, "--normalize", -21, "--ceiling", -2)
    run.client(*render, "--range", origin, origin + rate * 2 // 5 - 1, codes=(1,))
    run.client(*render, "--range", origin + frames, origin + frames + rate, codes=(1,))
    run.client(*render, "--range", origin, origin + frames, "--layout", "F", codes=(1,))
    run.client("--analyze-playlist", session, "r", "--range", origin, origin + frames,
               "--edges", "voice", "--threshold-dbfs", 0, codes=(1,))
    out = run.root / "refused"
    alias = run.root / f"link{rate}.wav"
    alias.symlink_to(integer)
    # Reject after several blocks of valid samples have entered the private stage.
    corrupt = run.root / f"nonfinite{rate}.wav"
    corrupt.write_bytes(floating.read_bytes()[:-4] + struct.pack("<f", math.nan))
    existing = run.root / f"empty{rate}"
    existing.mkdir()
    run.client("--encode-set", integer, "--out", existing, "--formats", "flac", codes=(1,))
    for source, codecs in [(integer, "opus,opus"), (floating, "mp3,flac"), (alias, "flac"),
                           (corrupt, "opus,mp3")]:
        run.client("--encode-set", source, "--out", out, "--formats", codecs, codes=(1,))


def check_short_batch(run):
    """A later codec can invalidate an otherwise good FLAC. No partial package."""
    source = run.root / "one.wav"
    pcm = struct.pack("<hh", 16384, -16384)
    with wave.open(str(source), "wb") as wav:
        wav.setparams((2, 2, 48000, 0, "NONE", "not compressed"))
        wav.writeframes(pcm)
    single = run.root / "one-flac"
    result = run.client("--encode-set", source, "--out", single, "--formats", "flac",
                        "--quality", "compact", new=single)
    item, = result["outputs"]
    expect(item, codec="flac", preset="2", frames=1, rate=48000, channels=2)
    assert flac_pcm(run, single / "render.flac") == pcm
    folder = run.root / "compact"
    report = run.client("--encode-set", source, "--out", folder, "--formats", "flac,mp3",
                        "--quality", "compact", new=folder, codes=(0, 1))
    # A different FFmpeg may preserve a single frame. Accept only a complete,
    # independently decodable batch, or refusal with no new files at all.
    if report is None:
        print("PASS one-frame batch refused atomically")
        return
    assert {p.name for p in folder.iterdir()} == {"report.tsv", "render.flac", "render.mp3"}
    flac, mp3 = report["outputs"]
    expect(flac, codec="flac", frames=1, rate=48000, channels=2)
    expect(mp3, codec="mp3", frames=1, rate=48000, channels=2)
    assert flac_pcm(run, folder / "render.flac") == pcm
    assert len(run.ffmpeg("-i", folder / "render.mp3", "-f", "f32le", "-").stdout) == 8
    print("PASS one-frame batch decoded in full")


def check(run):
    tracks = []
    for rate, origin, bits, quality in [(44100, 2**32 + 73, 24, "standard"),
                                        (48000, 731, 16, "high")]:
        session, pcm, first, end = fixture(run.root, rate, origin)
        frames = len(pcm) // 2
        span = check_edges(run, session, rate, origin, frames, first, end)
        samples = pcm[2 * (span[0] - origin):]
        wav, payload = render(run, session, rate, span, samples, bits)
        floating, _ = render(run, session, rate, span, samples, 32)
        refusals(run, session, origin, frames, rate, wav, floating)
        tracks.append(package(run, wav, payload, rate, bits, quality))
    check_movie(run, *tracks)
    check_short_batch(run)
    print(f"PASS {run.rejections} refusals, inputs and existing outputs unchanged, no staging debris")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("launcher", type=Path)
    launcher = parser.parse_args().launcher.resolve(strict=True)
    if not __debug__:
        parser.error("run without -O to enable all PCM checks")
    modes = ("--render-playlist", "--analyze-playlist", "--encode-set",
             "--audio-streams", "--extract-stream")
    script = launcher.read_text(encoding="utf-8")
    if launcher.name != "start.sh" or not all(mode in script for mode in modes):
        parser.error("expected a GPUI/start.sh with offline delivery commands")
    with tempfile.TemporaryDirectory(prefix="radour-roundtrip-") as temp:
        check(Run(launcher, Path(temp).resolve()))
