# SPDX-License-Identifier: GPL-3.0-or-later
"""Black-box PCM interchange tests. Pass an installed Linux GPUI/bin/daw-lab."""

import argparse
import errno
import json
from pathlib import Path
import resource
import signal
import struct
import subprocess
import tempfile

from test_delivery_roundtrip import Run, expect, snapshot


RATE = 96000
CHANNELS = 3
START = (1 << 32) + 37
FRAMES = 65539  # Odd payload for 24-bit PCM. Last block is only three frames.
OFFSET = 19
SILENCE = 8193
CONTAINERS = ("wav", "aiff", "caf", "w64")
SEED = (1 << 64) - 1


def extension(container, depth):
    return "aifc" if (container, depth) == ("aiff", "f32") else container


def project(root, source, frames, channels=CHANNELS, origin=START - OFFSET, offset=0):
    """Make a single unprocessed region, without starting an audio server."""
    directory = root / "Монтаж 96"
    media = directory / "interchange" / directory.name / "audiofiles"
    media.mkdir(parents=True, exist_ok=True)
    session = directory / (directory.name + ".ardour")
    unit = 282240000 // RATE
    sources = "".join(f'<Source id="a{c}" name="{source}" channel="{c}" type="audio"/>'
                      for c in range(channels))
    mapping = " ".join(f'source-{c}="a{c}"' for c in range(channels))
    session.write_text(f"""<Session version="7003" name="{directory.name}" sample-rate="{RATE}">
<Config/><TempoMap superclocks-per-second="282240000"/><Sources>{sources}</Sources>
<Routes><Route name="PCM" id="r" audio-playlist="pl">
<PresentationInfo order="1" flags="AudioTrack"/></Route></Routes>
<Playlists><Playlist id="pl">
<Region name="PCM" id="1" type="audio" channels="{channels}" {mapping}
 length="a{frames * unit}@a{origin * unit}" start="a{offset * unit}"
 fade-in-active="0" fade-out-active="0"/>
</Playlist></Playlists></Session>""", encoding="utf-8")
    return session, media / source


def fixture(root):
    # All values are exactly representable in Float32. Include both rails,
    # halfway ties at both integer depths and channel-specific low bits.
    motif = [(1., -1., 0.), (3 / 65536, -5 / 65536, 1 / 65536),
             (3 / 2**24, -5 / 2**24, 1 / 2**24)]
    motif.extend(((i - 124) / 128, (87 - i) / 256, (257 * i + 1) / 2**23)
                 for i in range(251))
    frames = [(0., 0., 0.)] * SILENCE
    frames.extend(motif[i % len(motif)] for i in range(FRAMES - SILENCE))
    frames[-1] = (0.25, -0.75, 0.125)
    samples = [v for frame in frames for v in frame]
    # The frames just outside the requested range must never reach the quantizer.
    guard = struct.pack("<3f", 1.25, -1.5, 0.5)
    body = guard * OFFSET + struct.pack(f"<{len(samples)}f", *samples) + guard
    count = OFFSET + FRAMES + 1
    session, path = project(root, "Исходник.wav", count)
    stride = CHANNELS * 4
    path.write_bytes(struct.pack("<4sI4s4sIHHIIHH4sII4sI", b"RIFF", len(body) + 48,
                                 b"WAVE", b"fmt ", 16, 3, CHANNELS, RATE, RATE * stride,
                                 stride, 32, b"fact", 4, count, b"data", len(body)) + body)
    return session, path, samples


def render(run, session, out, container, depth, *, start=START, frames=FRAMES,
           seed=None, reject=False, limited=False):
    def limit_file():
        # Bound all writes even if the client ignores --range and starts at zero.
        # With SIGXFSZ ignored, write(2) reports EFBIG as a normal I/O failure.
        signal.signal(signal.SIGXFSZ, signal.SIG_IGN)
        size = 65536 if limited else 16 * 1024 * 1024
        resource.setrlimit(resource.RLIMIT_FSIZE, (size, size))

    target = out.name if out.parent == run.root else out
    args = [run.launcher, "--render-playlist", session, "r", "--out", target,
            "--container", container, "--format", depth, "--range", start, start + frames]
    if container == "wav":
        args.append("--bwf")
    if seed is not None:
        args.extend(("--tpdf-seed", seed))
    before = snapshot(run.root)
    result = subprocess.run(list(map(str, args)), cwd=run.root, env=run.env, timeout=20,
                            capture_output=True, stdin=subprocess.DEVNULL,
                            preexec_fn=limit_file)
    after = snapshot(run.root)
    if not reject:
        assert out not in before and out.is_file() and not out.is_symlink(), (args, result.stderr)
        del after[out]
    if before != after:
        changed = [p for p in before.keys() | after.keys() if before.get(p) != after.get(p)]
        raise AssertionError(f"Unexpected changes after {args}: {changed}")
    assert result.returncode == int(reject), (args, result.returncode, result.stderr)
    if reject:
        assert not result.stdout and result.stderr.startswith(b"Radour:"), (args, result)
        run.rejections += 1
    return result.stderr


def decode(run, path, container, depth, frames=FRAMES, channels=CHANNELS, stamp=START):
    info = json.loads(run.process("ffprobe", "-v", "error", "-show_entries",
                                  "stream=codec_name,channels,sample_rate:format=format_name:"
                                  "format_tags=time_reference", "-of", "json", path).stdout)
    stream, = info["streams"]
    codec = "pcm_" + depth + ("be" if container == "aiff" else "le")
    expect(stream, codec_name=codec, channels=channels, sample_rate=str(RATE))
    assert info["format"]["format_name"] == container, info
    tag = info["format"].get("tags", {}).get("time_reference")
    assert tag == (str(stamp) if container == "wav" else None), info
    pcm = run.ffmpeg("-i", path, "-map", "0:a:0", "-threads", 1, "-c:a", "pcm_f32le",
                     "-f", "f32le", "-").stdout
    assert len(pcm) == frames * channels * 4, (path, len(pcm))
    return pcm


def check_noise(pcm, samples, depth):
    """Measure quantization error and the actual noise on a digital silence plateau."""
    scale = 1 << (int(depth[1:]) - 1)
    values = struct.unpack(f"<{len(samples)}f", pcm)
    assert all(abs(actual - ref) * scale <= 1.5 for actual, ref in zip(values, samples))
    planes = [values[i:SILENCE * CHANNELS:CHANNELS] for i in range(CHANNELS)]
    assert len(set(planes)) == CHANNELS
    for plane in planes:
        # Rounded TPDF on zero has probabilities 1/8, 3/4, 1/8.
        assert set(plane) == {-1 / scale, 0., 1 / scale}
        for sign in (-1, 1):
            assert 0.10 < plane.count(sign / scale) / SILENCE < 0.15


def matrix(run, session, samples):
    for depth in ("f32", "s16", "s24"):
        if depth == "f32":
            expected = samples
        else:
            scale = 1 << (int(depth[1:]) - 1)
            expected = [min(round(v * scale), scale - 1) / scale for v in samples]
        plain = struct.pack(f"<{len(samples)}f", *expected)
        noise = None
        for container in CONTAINERS:
            out = run.root / ("Контроль." + extension(container, depth))
            render(run, session, out, container, depth)
            pcm = decode(run, out, container, depth)
            assert pcm == plain, (container, depth, "undithered PCM")
            # Refuse replacing an existing real render, even with a new range.
            render(run, session, out, container, depth, frames=1, reject=True)
            out.unlink()
            if depth != "f32":
                render(run, session, out, container, depth, seed=SEED)
                pcm = decode(run, out, container, depth)
                if noise is None:
                    check_noise(pcm, samples, depth)
                    noise = pcm
                assert pcm == noise, (container, depth, "TPDF changed across containers")
                out.unlink()
        print(f"PASS {depth}: {FRAMES} frames x {CHANNELS} channels, {RATE} Hz, all four containers")


def boundaries(run, session, source):
    # A track starting after frame 2**32 must not force a 4-billion-frame
    # allocation. Render a real window that straddles the boundary instead.
    large = (1 << 20) + 3
    start = START + FRAMES + 1 - large
    out = session.parent / "Через границу.WAV"
    render(run, session, out, "wav", "f32", start=start, frames=large)
    pcm = decode(run, out, "wav", "f32", large, stamp=start)
    body = source.read_bytes()[56:]  # Include both over-full-scale guard frames.
    leading = len(pcm) - len(body)
    assert pcm.endswith(body) and pcm.count(0, 0, leading) == leading
    out.unlink()

    # Quantization fails in the very last frame after many staged writes.
    for depth in ("s16", "s24"):
        for container in CONTAINERS:
            out = session.parent / ("Предел." + extension(container, depth))
            message = render(run, session, out, container, depth, frames=FRAMES + 1, reject=True)
            assert b"full scale" in message, message

    # Estimate the first Float32 file >= 4 GiB before any RF64 expansion.
    # Limit even valid requests to 64 KiB per child.
    for container, header in (("wav", 668), ("aiff", 72), ("caf", 68), ("w64", 144)):
        stride = CHANNELS * 4
        first_large = ((1 << 32) - header + stride - 1) // stride
        out = run.root / ("Предел." + extension(container, "f32"))
        for frames in (first_large - 1, first_large):
            error = render(run, session, out, container, "f32", frames=frames,
                           reject=True, limited=True)
            if container == "aiff" and frames >= first_large:
                assert b"4 GiB" in error, error
            else:
                assert f"os error {errno.EFBIG}".encode() in error, error
        # The same target should remain usable immediately after the failure.
        render(run, session, out, container, "f32", start=START + FRAMES - 1, frames=1)
        assert decode(run, out, container, "f32", 1, stamp=START + FRAMES - 1) == body[-24:-12]
        out.unlink()
    print("PASS 1048579-frame BWF, final overload, 4 GiB limits, bounded writes and retry")


def aliases(run, session, source):
    render(run, session, source, "wav", "f32", reject=True)
    for folder in (run.root, session.parent):
        for container in CONTAINERS:
            out = folder / ("Занято." + extension(container, "s24"))
            out.hardlink_to(source)
            render(run, session, out, container, "s24", reject=True)
            out.unlink()
            out.symlink_to(session)
            render(run, session, out, container, "s24", reject=True)
            out.unlink()
            out.symlink_to("отсутствует")
            render(run, session, out, container, "s24", reject=True)
            out.unlink()
    print("PASS source, hard links, existing and dangling symlinks in project and external cwd")


def sparse_tail(run):
    # Keep the sparse RF64 outside the output subtree scanned by snapshot().
    # Even on a regression the client may only write 64 KiB to the destination.
    with tempfile.TemporaryDirectory(dir=run.root) as scratch:
        root = Path(scratch)
        dest = root / "Результат"
        dest.mkdir()
        isolated = Run(run.launcher, dest)
        offset = (1 << 32) - 19
        frames = 4099
        session, source = project(root, "Разреженный.wav", frames, 1, START, offset)
        count = offset + frames
        size = count * 2
        sentinel = (1 << 32) - 1
        header = struct.pack("<4sI4s4sIQQQI4sIHHIIHH4sI", b"RF64", sentinel, b"WAVE",
                             b"ds64", 28, size + 72, size, count, 0, b"fmt ", 16, 1,
                             1, RATE, RATE * 2, 2, 16, b"data", sentinel)
        samples = [((i * 197 + 31) % 65536) - 32768 for i in range(frames)]
        with source.open("wb") as stream:
            # Check hole support with a small allocation before a multi-GiB seek.
            stream.seek(1024 * 1024)
            stream.write(b"\0")
            stream.flush()
            if source.stat().st_blocks * 512 >= 1024 * 1024:
                raise RuntimeError("RF64 test needs a temporary filesystem with sparse files")
            stream.seek(0)
            stream.write(header)
            stream.seek(offset * 2, 1)
            stream.write(struct.pack(f"<{frames}h", *samples))
        info = source.stat()
        assert info.st_size == len(header) + size and info.st_blocks * 512 < 1024 * 1024
        before = session.read_bytes()
        second_skip = 28
        for skip, container in ((0, "w64"), (second_skip, "caf")):
            # Second region starts above 2**32 in the source itself.
            if skip:
                session, _ = project(root, source.name, frames - skip, 1, START, offset + skip)
                before = session.read_bytes()
            out = dest / ("Хвост." + container)
            render(isolated, session, out, container, "s16", frames=frames - skip, limited=True)
            pcm = decode(isolated, out, container, "s16", frames - skip, 1)
            assert pcm == struct.pack(f"<{frames - skip}f", *(x / 32768 for x in samples[skip:]))
            assert session.read_bytes() == before and source.stat().st_ctime_ns == info.st_ctime_ns
            out.unlink()
        with source.open("r+b") as stream:
            stream.truncate(info.st_size - 1)
        truncated = source.stat()
        render(isolated, session, dest / "Обрыв.caf", "caf", "s16", frames=frames - second_skip,
               limited=True, reject=True)
        assert session.read_bytes() == before and source.stat().st_ctime_ns == truncated.st_ctime_ns
        run.rejections += isolated.rejections
        print(f"PASS RF64 tail at offsets {offset} and {offset + second_skip}, "
              f"{info.st_size} logical bytes, {info.st_blocks * 512} allocated")


def damaged_inputs(run, original):
    """Distinguish a malformed file from valid PCM shorter than the project."""
    for container in CONTAINERS:
        for depth in ("s24", "f32"):
            with tempfile.TemporaryDirectory(dir=run.root) as scratch:
                name = "Копия." + extension(container, depth)
                session, source = project(Path(scratch), name, FRAMES, origin=START)
                out = session.parent / "Возврат.caf"
                render(run, original, source, container, depth)
                good = source.read_bytes()
                expected = decode(run, source, container, depth)

                # Physically remove audio (not just the odd alignment byte).
                source.write_bytes(good[:-2])
                render(run, session, out, "caf", "f32", reject=True)

                if depth == "f32":
                    # Preserve every header and byte count. Only the last sample
                    # of channel 3 is damaged, after all preceding blocks were read.
                    endian = ">" if container == "aiff" else "<"
                    for value in (float("nan"), float("-inf")):
                        source.write_bytes(good[:-4] + struct.pack(endian + "f", value))
                        render(run, session, out, "caf", "f32", reject=True)

                # All chunk sizes now agree, but the session requires one more frame.
                source.unlink()
                render(run, original, source, container, depth, frames=FRAMES - 1)
                short = decode(run, source, container, depth, FRAMES - 1)
                assert short == expected[:-CHANNELS * 4], (container, depth)
                render(run, session, out, "caf", "f32", reject=True)

                # Restore in place. A refusal must neither poison the next read
                # nor leave a file that prevents publication at the same path.
                source.write_bytes(good)
                render(run, session, out, "caf", "f32")
                assert decode(run, out, "caf", "f32") == expected, (container, depth)
    print("PASS truncated PCM, non-finite tails, short regions, restored input and retry")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("client", type=Path)
    args = parser.parse_args()
    if not __debug__:
        parser.error("Assertions must be enabled")
    client = args.client.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="radour-pcm-") as folder:
        run = Run(client, Path(folder))
        session, source, samples = fixture(run.root)
        matrix(run, session, samples)
        boundaries(run, session, source)
        aliases(run, session, source)
        sparse_tail(run)
        damaged_inputs(run, session)
        print(f"PASS {run.rejections} refusals, inputs and existing files unchanged")


if __name__ == "__main__":
    main()
