# SPDX-License-Identifier: GPL-3.0-or-later
"""Linux CLI publication races and capture recovery. Pass an installed GPUI/start.sh."""

import argparse
from contextlib import contextmanager
import ctypes
import json
import os
from pathlib import Path
import select
import signal
import struct
import subprocess
import tempfile
import time

from test_delivery_roundtrip import Run, expect, fixture, flac_pcm, snapshot, wav_data


RATE = 48000
START = 2**32 + 181
WINDOW, STEP = 32771, 48000
PASSES = (3 * WINDOW + 17, 4 * WINDOW + 19)
GROUP = (45037, 62011)
# The second track is safe. Nine armed tracks span two export batches.
TRACKS = [dict(id=f"Вход {i + 1}", inputs=ports, armed=i != 1, record_safe=i == 1)
          for i, ports in enumerate([[7], [2], [1, 0], [3], [4], [5], [6], [2], [0], [7]])]
ORDER = [port for track in TRACKS if track["armed"] for port in track["inputs"]]
PLAN = dict(version=2, batch=".radour-group-qa", inputs=8, tracks=TRACKS,
            rate=RATE, start=START, end=START + GROUP[1])
PLAN_BYTES = json.dumps(PLAN, ensure_ascii=False, separators=(",", ":")).encode()


def pcm(ports, frames):
    # Every port has a distinct range. The prime period straddles I/O blocks.
    pattern = b"".join(struct.pack("<f", (p * 512 + i - 2048) / 4096)
                       for i in range(257) for p in ports)
    return (pattern * (frames // 257 + 1))[:4 * len(ports) * frames]


def schedule(group):
    end = GROUP[1] if group else WINDOW
    return struct.pack("<4sI8sIH2sqqq", b"rdtk", 120, b"Radour01", RATE,
                       len(ORDER) if group else 4, b"GP" if group else b"",
                       START, START + end, -1 if group else STEP)

# Fixed vectors from libblake3 1.8.7, no hash extension needed at runtime.
# BINDING = BLAKE3(PLAN_BYTES). Receipts follow capture/takes/journal.rs:
# BLAKE3(schedule + LE64(frames) + BLAKE3(packed PCM) + optional group binding).
BINDING = "e47d6df8c0710dda50a4c4b50955a02fe0e8ba61e352549c9f5dcd8140cb3ba5"
RECEIPTS = {
    98330: "17c05ac9aa0d929faa41c3e16ff7e694edc3ad526d8ede27e393254e7204ab4f",
    131103: "250a2fb19e3dcf354c3d631e1957a61bbfa15e469bf0f784fcb285d055d19623",
    45037: "6e5e6fed8d9147e6c7f9c86ee4793c23791648f03aacf174737dfb2ba1420e55",
    62011: "c0bff34e38a573fc1007084c53356798ebe4b6483415199be8460a6d5ea1d088",
}


def capture(group, *, torn=False, pending=False, short=False):
    """Emit the capture BWF, including reserved JUNK and two journal checkpoints."""
    older, newest = GROUP if group else PASSES
    if short:
        newest = older
    ports = ORDER if group else range(4)
    channels = len(ports)
    frames = 0 if pending else newest
    align = 4 * channels
    fmt = struct.pack("<IHHIIHHH", 18, 3, channels, RATE, RATE * align, align, 32, 0)
    bext = bytearray(602)
    bext[:11] = b"Radour take"
    bext[256:262] = b"Radour"
    struct.pack_into("<Q", bext, 338, START)
    body = (b"WAVEJUNK" + struct.pack("<I", 28) + bytes(28) + b"fmt " + fmt
            + b"fact" + struct.pack("<II", 4, frames)
            + b"bext" + struct.pack("<I", len(bext)) + bext + schedule(group))
    for n in (older if pending else newest, newest):
        body += struct.pack("<Q", n) + bytes.fromhex(RECEIPTS[n])
    if group:
        body += b"rdgp" + struct.pack("<I", 32) + bytes.fromhex(BINDING)
    body += b"data" + struct.pack("<I", frames * align)
    payload = pcm(ports, newest)
    if torn:
        payload = payload[:-1]
    return b"RIFF" + struct.pack("<I", len(body) + frames * align) + body + payload


def check_bwf(path, stamp, channels, expected):
    raw = path.read_bytes()
    stride = 4 * channels
    assert raw[:4] == b"RIFF" and raw[8:12] == b"WAVE"
    assert struct.unpack_from("<I", raw, 4)[0] + 8 == len(raw)
    chunks = {}
    pos = 12
    while pos < len(raw):
        name, size = struct.unpack_from("<4sI", raw, pos)
        pos += 8
        assert name not in chunks and pos + size <= len(raw)
        chunks[name] = raw[pos:pos + size]
        pos += size + (size & 1)
    assert pos == len(raw)
    fmt = struct.unpack_from("<HHIIHH", chunks[b"fmt "])
    assert fmt == (3, channels, RATE, RATE * stride, stride, 32)
    assert struct.unpack_from("<Q", chunks[b"bext"], 338)[0] == stamp
    assert struct.unpack("<I", chunks[b"fact"])[0] * stride == len(expected)
    assert chunks[b"data"] == expected, path


def benchmark(run, command, expected, output=None):
    """Time fresh clients and check each report and output outside the timer."""
    if run.quick:
        return
    before = snapshot(run.root)
    samples = []
    for _ in range(20):
        with tempfile.TemporaryDirectory(dir=run.root, prefix="Повтор ") as folder:
            args = list(command)
            if output:
                new = Path(folder) / output.name
                args[args.index("--out") + 1] = new
            start = time.perf_counter_ns()
            response = run.process(run.launcher, *args)
            samples.append((time.perf_counter_ns() - start) / 1e6)
            report = json.loads(response.stdout)
            if output:
                assert list(Path(folder).iterdir()) == [new] and not new.is_symlink()
                if "output" in expected:
                    report = dict(report)
                    assert report.pop("output") == str(new)
                    report["output"] = str(output)
                if output.is_dir():
                    assert {p.name for p in new.iterdir()} == {p.name for p in output.iterdir()}
                    for item in output.iterdir():
                        other = new / item.name
                        assert not other.is_symlink() and other.read_bytes() == item.read_bytes()
                else:
                    assert new.read_bytes() == output.read_bytes()
            assert report == expected, command[0]
    assert snapshot(run.root) == before
    samples.sort()
    print(f"PASS {command[0]} x20, p50 {samples[9]:.2f}, p95 {samples[18]:.2f}, "
          f"max {samples[-1]:.2f} ms")


@contextmanager
def staged(run, args, destination):
    """Pause only our own client, after it has checked the new name and begun staging."""
    parent = destination.parent
    assert not destination.exists()
    libc = ctypes.CDLL(None, use_errno=True)
    fd = libc.inotify_init1(os.O_CLOEXEC)
    if fd < 0:
        raise OSError(ctypes.get_errno(), "inotify_init1")
    try:
        if libc.inotify_add_watch(fd, os.fsencode(parent), 0x100) < 0:  # IN_CREATE
            raise OSError(ctypes.get_errno(), "inotify_add_watch")
        proc = subprocess.Popen([str(run.launcher), *map(str, args)], cwd=run.root, env=run.env,
                                stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                                stderr=subprocess.PIPE)
        try:
            if not select.select([fd], [], [], 5)[0]:
                raise TimeoutError(f"{args[0]} did not enter staging")
            proc.send_signal(signal.SIGSTOP)
            status = os.waitid(os.P_PID, proc.pid, os.WSTOPPED | os.WEXITED | os.WNOWAIT)
            assert status.si_code == os.CLD_STOPPED, f"missed staging window for {args[0]}"
            event = os.read(fd, 4096)
            name = os.fsdecode(event[16:].split(b"\0", 1)[0])
            stage = parent / name
            assert name.startswith(".") and stage.exists() and not destination.exists(), stage
            yield proc, stage
        finally:
            if proc.poll() is None:
                proc.kill()
            proc.communicate(timeout=10)
    finally:
        os.close(fd)


def resume_refused(proc):
    proc.send_signal(signal.SIGCONT)
    stdout, stderr = proc.communicate(timeout=10)
    assert proc.returncode == 1 and not stdout and stderr.startswith(b"Radour:"), (stdout, stderr)


def without_stage(root, stage):
    return {p: v for p, v in snapshot(root).items() if p != stage and stage not in p.parents}


def race(run, slow, fast, out):
    """Both processes pass the 'destination is new' precondition before publication."""
    before = snapshot(run.root)
    with staged(run, slow, out) as (proc, stage):
        assert without_stage(run.root, stage) == before
        result = run.client(*fast, new=out)
        won = without_stage(run.root, stage)
        resume_refused(proc)
    assert without_stage(run.root, stage) == won, "loser changed winner or inputs"
    if stage.exists():
        # r03-s: a PersistError still owns the file when main calls process::exit.
        # Prove this is the loser's entire output, not a random temporary name.
        assert stage.is_file() and not stage.is_symlink() and stage.name.startswith(".tmp")
        reference = out
        if slow != fast:
            reference = run.root / f"Эталон {out.name}"
            control = tuple(reference if arg == out else arg for arg in slow)
            run.client(*control, new=reference)
        assert stage.read_bytes() == reference.read_bytes()
        run.leaks.append(slow[0])
        print(f"DEFECT {slow[0]} left {stage.stat().st_size} staged bytes after refusal")
    else:
        assert snapshot(run.root) == won
    run.client(*fast, codes=(1,))
    print(f"PASS no overwrite: {fast[0]} won, {slow[0]} refused after competing publication")
    return result


def verify_passes(report, frames, split=None):
    count = (frames + WINDOW - 1) // WINDOW
    expect(report, frames=frames, channels=4, rate=RATE, pass_count=count, time_reference=START,
           punch=dict(start=START, end=START + WINDOW, repeat_every=STEP),
           split_bytes=count * 668 + 16 * frames)
    assert len(report["passes"]) == count
    if split:
        assert {p.name for p in split.iterdir()} == {f"pass-{i + 1:04}.wav" for i in range(count)}
        data = pcm(range(4), frames)
    for i, row in enumerate(report["passes"]):
        offset, absolute = i * WINDOW, START + i * STEP
        n = min(WINDOW, frames - offset)
        expect(row, index=i, frames=n, file=f"pass-{i + 1:04}.wav", partial=n < WINDOW,
               source=dict(start=offset, end=offset + n),
               input=dict(start=absolute, end=absolute + n),
               timeline=dict(start=START, end=START + n), time_reference=START)
        if split:
            check_bwf(split / row["file"], START, 4, data[16 * offset:16 * (offset + n)])


def passes(run):
    broken = run.root / "Сорванный дубль.partial"
    full = run.root / "Закрытый дубль.partial"
    restored = run.root / "Все проходы.wav"
    prefix = run.root / "Восстановлено до сбоя.wav"
    broken.write_bytes(capture(False, pending=True, torn=True))
    full.write_bytes(capture(False))

    def recover(source, output):
        return "--recover-passes", source, "--out", output

    result = race(run, recover(broken, restored), recover(full, restored), restored)
    verify_passes(result, PASSES[1])
    assert restored.read_bytes() == full.read_bytes()

    # Neither checkpoint survives a corrupted first frame. Restore the
    # fixture's verified prefix and retry with exactly the same arguments.
    cmd = recover(broken, prefix)
    initial = broken.read_bytes()
    damaged = bytearray(initial)
    damaged[832] ^= 1  # 704-byte capture header plus the 128-byte rdtk chunk
    broken.write_bytes(damaged)
    run.client(*cmd, codes=(1,))
    broken.write_bytes(initial)
    recovered = run.client(*cmd, new=prefix)
    verify_passes(recovered, PASSES[0])
    assert prefix.read_bytes() == capture(False, short=True)
    benchmark(run, cmd, recovered, prefix)
    listing = ("--list-passes", prefix)
    listed = run.client(*listing)
    expect(listed, status="listed", input=str(prefix), output=None)
    verify_passes(listed, PASSES[0])
    benchmark(run, listing, listed)

    damaged = run.root / "Неполный финал.wav"
    damaged.write_bytes(full.read_bytes()[:-1])
    run.client("--list-passes", damaged, codes=(1,))
    folder = run.root / "Проходы по одному"
    run.client("--split-passes", damaged, "--out", folder, codes=(1,))
    result = race(run, ("--split-passes", restored, "--out", folder),
                  ("--split-passes", prefix, "--out", folder), folder)
    verify_passes(result, PASSES[0], folder)
    benchmark(run, ("--split-passes", prefix, "--out", folder), result, folder)

    # A same-size edit after opening the source must prevent publication.
    changing = run.root / "Изменяемый дубль.wav"
    original = restored.read_bytes()
    changing.write_bytes(original)
    target = run.root / "После изменения"
    cmd = ("--split-passes", changing, "--out", target)
    with staged(run, cmd, target) as (proc, stage):
        with changing.open("r+b") as f:
            f.seek(-4, os.SEEK_END)
            f.write(struct.pack("<f", 0.875))
        before = without_stage(run.root, stage)
        resume_refused(proc)
    assert snapshot(run.root) == before
    changing.write_bytes(original)
    verify_passes(run.client(*cmd, new=target), PASSES[1], target)
    print("PASS passes: checked checkpoint fallback, torn final, corrupt prefix and changed source")


def verify_group(report, pending, folder=None):
    frames = GROUP[0 if pending else 1]
    ignored = (GROUP[1] - GROUP[0]) * len(ORDER) * 4 - 1 if pending else 0
    tracks = {f"track-{i + 1:04}.wav": t for i, t in enumerate(TRACKS) if t["armed"]}
    state = "published" if folder else ("pending" if pending else "ready")
    expect(report, state=state, recovered=bool(folder), partial=pending, rate=RATE,
           inputs=8, channels=len(ORDER), frames=frames, end=START + frames, time_reference=START,
           requested_end=START + GROUP[1], ignored_bytes=ignored, tracks=TRACKS, files=list(tracks),
           output_bytes=len(tracks) * 668 + frames * len(ORDER) * 4)
    if folder:
        assert {p.name for p in folder.iterdir()} == {*tracks, "manifest.json"}
        manifest = json.loads((folder / "manifest.json").read_bytes())
        expect(manifest, tracks=TRACKS, frames=frames, start=START, rate=RATE, inputs=8,
               restored=dict(partial=pending, requested_end=START + GROUP[1], ignored_bytes=ignored))
        for (name, track), entry in zip(tracks.items(), manifest["files"], strict=True):
            expect(entry, id=track["id"], name=name)
            check_bwf(folder / name, START, len(track["inputs"]), pcm(track["inputs"], frames))


def groups(run):
    ready = run.root / "Группа сохранена"
    pending = run.root / "Группа оборвана"
    for folder, partial in [(pending, True), (ready, False)]:
        folder.mkdir()
        (folder / "plan.json").write_bytes(PLAN_BYTES)
        source = folder / (".radour-тест.partial" if partial else "capture.wav")
        source.write_bytes(capture(True, pending=partial, torn=partial))
        verify_group(run.client("--list-group", folder), partial)

    target = run.root / "Победитель гонки"
    result = race(run, ("--recover-group", pending, "--out", target),
                  ("--recover-group", ready, "--out", target), target)
    verify_group(result, False, target)
    verify_group(run.client("--list-group", target), False, target)

    output = run.root / "Повтор после сбоя"
    recover = ("--recover-group", pending, "--out", output)
    plan = pending / "plan.json"
    changed = json.loads(PLAN_BYTES)
    changed["tracks"][2]["inputs"] = [8, 0]  # outside the physical bus
    plan.write_text(json.dumps(changed), encoding="utf-8")
    run.client("--list-group", pending, codes=(1,))
    run.client(*recover, codes=(1,))
    plan.write_bytes(PLAN_BYTES)

    # Kill only the new child, with no external decoder involved. The private
    # temporary directory may survive, but the public name must remain free.
    before = snapshot(run.root)
    with staged(run, recover, output) as (proc, stage):
        proc.kill()
        proc.communicate(timeout=10)
        assert proc.returncode == -signal.SIGKILL
    assert not output.exists() and without_stage(run.root, stage) == before
    assert not (stage.stat().st_mode & 0o077), stage
    saved = run.client(*recover, new=output)
    verify_group(saved, True, output)
    benchmark(run, recover, saved, output)
    listing = ("--list-group", output)
    listed = run.client(*listing)
    verify_group(listed, True, output)
    benchmark(run, listing, listed)
    run.client(*recover, codes=(1,))

    # Damage a disposable copy, leaving both successful publications intact.
    copy = run.root / "Повреждённая копия"
    copy.mkdir()
    for path in output.iterdir():
        data = path.read_bytes()
        if path.name == "track-0010.wav":
            data = data[:-1] + bytes([data[-1] ^ 1])
        (copy / path.name).write_bytes(data)
    run.client("--list-group", copy, codes=(1,))
    print("PASS group: 9 tracks, safe track excluded, invalid plan, SIGKILL, retry, corrupt BWF")



def delivery(run):
    session, samples, first, end = fixture(run.root, RATE, 0)
    dest = run.root / "Отрывок с начала.wav"

    def render(target, out):
        return ("--render-playlist", session, "r", "--out", out, "--range", first, end,
                "--normalize", target, "--ceiling", -2, "--bwf")

    if not run.render_only:
        # An invalid source channel must be refused even with a valid track id.
        xml = session.read_bytes()
        session.write_bytes(xml.replace(b'channel="1"', b'channel="2"'))
        run.client(*render(-18, dest), codes=(1,))
        session.write_bytes(xml)
    report = race(run, render(-24, dest), render(-18, dest), dest)
    n = report["normalization"]
    expect(n["plan"], target_lufs=-18)
    expect(n, encoded_target_met=True)
    values = samples[2 * first:2 * end]
    gain = n["plan"]["gain_linear"]
    expected = struct.pack(f"<{len(values)}f", *(s * gain / 32768 for s in values))
    assert wav_data(dest, RATE, 32, len(values) // 2, first) == expected
    if run.render_only:
        return
    benchmark(run, render(-18, dest), report, dest)

    # Competing directory producers with different payloads. Stage the pure
    # Rust process first so that the suspended child has no FFmpeg descendants.
    audio = session.parent / "interchange" / session.stem / "audiofiles" / "tone.wav"
    directory = run.root / "Готовые файлы"
    batch = ("--encode-set", audio, "--out", directory, "--formats", "flac")
    take = run.root / "Второй вход.wav"
    take.write_bytes(capture(False))
    result = race(run, ("--split-passes", take, "--out", directory), batch, directory)
    assert {p.name for p in directory.iterdir()} == {"report.tsv", "render.flac"}
    expect(result, frames=len(samples) // 2, bits=16, channels=2, rate=RATE)
    encoded = directory / "render.flac"
    assert flac_pcm(run, encoded) == struct.pack(f"<{len(samples)}h", *samples)
    imported = run.root / "Финальный звук.wav"
    extract = ("--extract-stream", encoded, 0, "--out", imported)
    report = race(run, render(-18, imported), extract, imported)
    expect(report, frames=len(samples) // 2, bytes=imported.stat().st_size)
    data = struct.pack(f"<{len(samples)}f", *(s / 32768 for s in samples))
    assert wav_data(imported, RATE, 32, len(samples) // 2) == data


def analysis(run):
    session, samples, first, end = fixture(run.root, RATE, 0)
    xml = session.read_text(encoding="utf-8")
    region = xml[xml.index("<Region "):xml.index("</Playlist>")]
    other = region.replace('id="1"', 'id="2" scale-amplitude="0.5"')
    session.write_text(xml.replace("</Playlist>", other + "</Playlist>"), encoding="utf-8")

    profile = run.root / "Уровни реплики.jsonl"
    cmd = ("--analyze-playlist", session, "r", "--range", first, end, "--profile", profile)
    info = race(run, cmd, cmd, profile)
    points = [json.loads(row) for row in profile.read_bytes().splitlines()]
    assert len(points) == info["profile"]["points"] == 11
    for i, point in enumerate(points):
        left = first + i * (RATE // 10)
        right = min(end, left + RATE // 10)
        expect(point, start=left, end=right, partial=right - left < RATE // 10,
               full_scale_samples=0)

    pair = run.root / "Сравнение двух дублей.wav"
    cmd = ("--compare-takes", session, "1", "2", "--fps", 25, "--out", pair)
    info = race(run, cmd, cmd, pair)
    gap = RATE // 2
    frames = len(samples) + gap
    expect(info["audition"], frames=frames, gap=gap, start_b=len(samples) // 2 + gap)
    half = struct.pack(f"<{len(samples)}f", *(s / 65536 for s in samples))
    assert wav_data(pair, RATE, 32, frames) == half + bytes(gap * 8) + half


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("launcher", type=Path)
    parser.add_argument("--quick", action="store_true", help="omit timing series")
    parser.add_argument("--render-only", action="store_true",
                        help="minimal reproducer with just two competing playlist renders")
    parser.add_argument("--reproduce-r03-s", action="store_true",
                        help="require the known temporary-file leaks on the old kit")
    args = parser.parse_args()
    launcher = args.launcher.resolve(strict=True)
    if not __debug__:
        parser.error("run without -O to enable all PCM checks")
    script = launcher.read_text(encoding="utf-8")
    commands = ["--render-playlist"]
    if not args.render_only:
        commands += ["--analyze-playlist", "--compare-takes", "--list-passes", "--split-passes",
                     "--recover-passes", "--list-group", "--recover-group", "--encode-set",
                     "--extract-stream"]
    if launcher.name != "start.sh" or not all(cmd in script for cmd in commands):
        parser.error("expected a GPUI/start.sh with offline delivery and recovery commands")
    leaks = []
    cases = (delivery,) if args.render_only else (passes, groups, delivery, analysis)
    for test in cases:
        with tempfile.TemporaryDirectory(prefix="radour-race-") as temp:
            run = Run(launcher, Path(temp).resolve())
            run.quick = args.quick
            run.render_only = args.render_only
            run.leaks = leaks
            test(run)
    if args.reproduce_r03_s:
        expected = ["--render-playlist"]
        if not args.render_only:
            expected += ["--render-playlist", "--analyze-playlist", "--compare-takes"]
        assert leaks == expected, leaks
        print(f"REPRODUCED r03-s: {len(leaks)} leaked files after ordinary publication failures")
    else:
        assert not leaks, f"staged files leaked after refusing to overwrite: {leaks}"
        print("PASS all competing publications cleaned up")
