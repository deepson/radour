#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Непрерывная запись Dummy с обычным сохранением и повторным открытием.

python3 -B tools/lab/perf/test_recording_span.py --seconds 3
По умолчанию тест записывает минимум 60 с аудио на частоте 48 кГц.
Требуются Linux, bubblewrap, настроенная сборка и соответствующий PREFIX.
Вся работа с движком идёт в новом tmpfs без сети, X11 и звуковых устройств.
"""
import argparse
import ast
import hashlib
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
from unittest.mock import patch
import xml.etree.ElementTree as ET

HERE = Path(__file__).resolve().parent
sys.dont_write_bytecode = True
sys.path.insert(0, str(HERE.parent / "experiments"))
import pending_experiment as experiment

stop = experiment.stop
RATE = stop.test_pcm.RATE


def probe_source(seconds):
    """Adapt only the temporary test executable. No engine function overrides."""
    replace = experiment.replace_once
    text = (HERE / "stop_probe.cc").read_text()
    text = replace(text, "const auto start = session.transport_sample ();", """
        const auto start = session.transport_sample ();
        if (start != 0) throw std::runtime_error ("Unexpected start position");
        // Cover input compensation and block boundaries before requesting stop.
        roll_frames += 2 * session.get_block_size ();""")
    text = replace(text, "Predicate predicate)", "Predicate predicate, gint64 limit = 15000000)")
    text = replace(text, "g_get_monotonic_time () + 15000000;", "g_get_monotonic_time () + limit;")
    text = replace(text, "start + roll_frames;\n\t\t});",
                   f"start + roll_frames;\n\t\t}}, {seconds + 30}LL * 1000000);")
    call = "measure (*session, std::stoi (argv[2]), std::stoi (argv[3]), peaks, std::stoi (argv[5]));"
    return replace(text, call, call + """
        std::ifstream input (session->path () + "/Base.pending", std::ios::binary);
        std::ofstream output ("pending.xml", std::ios::binary);
        output << input.rdbuf ();
        output.close ();
        if (!output) throw std::runtime_error ("Missing pending state");
        if (session->save_state ("Base", false) != 0) throw std::runtime_error ("Save failed");
""")


def make_fixture(seed, session, seconds):
    stop.make_fixture(seed, session, 1)
    # The original probe starts its reference clip at 60 s. Keep the same
    # clip in a clear area past the requested recording, even on long runs.
    path = session / "Base.ardour"
    xml = ET.parse(path)
    ticks = int(xml.find("TempoMap").get("superclocks-per-second"))
    begin = ticks * (seconds + 5)
    xml.find("Playlists/Playlist/Region").set("length", f"a{ticks // 10}@a{begin}")
    xml.find("Locations/Location[@flags='IsSessionRange']").set("end", f"a{begin + ticks // 10}")
    xml.write(path, encoding="utf-8", xml_declaration=True)
    return experiment.audio_state(path, 1)


def wav_hash(path, frames):
    """The configured capture format is mono IEEE float in a RIFF container."""
    raw = path.read_bytes()
    if raw[:12] != struct.pack("<4sI4s", b"RIFF", len(raw) - 8, b"WAVE"):
        raise ValueError(f"{path}: RIFF length")
    parts = {}
    pos = 12
    while pos < len(raw):
        kind, size = struct.unpack_from("<4sI", raw, pos)
        pos += 8
        if pos + size > len(raw) or kind in parts:
            raise ValueError(f"{path}: invalid WAV chunk {kind}")
        parts[kind] = memoryview(raw)[pos:pos+size]
        pos += size + (size & 1)
    fmt = parts[b"fmt "]
    tag, channels, hz, speed, align, bits = struct.unpack_from("<HHIIHH", fmt)
    if tag == 0xfffe and len(fmt) >= 40 and fmt[24:40] == bytes.fromhex("0300000000001000800000aa00389b71"):
        tag = 3  # WAVE_FORMAT_EXTENSIBLE, KSDATAFORMAT_SUBTYPE_IEEE_FLOAT
    if pos != len(raw) or (tag, channels, hz, speed, align, bits) != (3, 1, RATE, RATE*4, 4, 32):
        raise ValueError(f"{path}: expected mono float32 at {RATE} Hz")
    if b"fact" in parts and struct.unpack_from("<I", parts[b"fact"])[0] != frames:
        raise ValueError(f"{path}: inconsistent fact length")
    data = parts[b"data"]
    if len(data) != frames * 4 or any(data):
        raise ValueError(f"{path}: incorrect frame count or non-silent Dummy audio")
    return hashlib.sha256(raw).digest()


def verify(session, path, original, row):
    saved = experiment.audio_state(path, 2)
    experiment.verify_captures(session, original, saved, [row])
    rid, = saved.regions.keys() - original.regions.keys()
    clip = saved.regions[rid]
    xml = ET.parse(path)
    duration = f"a{row['frames'] * saved.ticks // RATE}@a0"
    if xml.getroot().get("sample-rate") != str(RATE) or clip["start"] != "a0" or clip["length"] != duration:
        raise ValueError(f"{path}: unexpected capture span {clip}")
    pair = [clip["source-0"], clip["source-1"]]
    parents = [r for r in xml.findall("Regions/Region[@whole-file='1']")
               if [r.get("source-0"), r.get("source-1")] == pair]
    if len(parents) != 1 or parents[0].get("length") != duration or parents[0].get("start") != "a0":
        raise ValueError(f"{path}: missing or misaligned whole-file region")
    for sid, side in zip(pair, ("L", "R")):
        name, channel, track = saved.sources[sid]
        source = xml.find(f"Sources/Source[@id='{sid}']")
        if (track != "Anna" or channel != "0" or not name.endswith(f"%{side}.wav") or
                source.get("natural-position") != "a0" or source.find("xruns") is not None):
            raise ValueError(f"{path}: bad source or dropout on {side} ({name})")
    return saved


def audio_hashes(session, saved, frames):
    audio = session / "interchange/Base/audiofiles"
    return {name: wav_hash(audio / name, frames)
            for name, _, track in saved.sources.values() if track == "Anna"}


def run(seconds):
    with tempfile.TemporaryDirectory(prefix="span-", dir="/tmp") as tmp:
        work = Path(tmp)
        binary = work / "probe"
        (work / "stop_probe.cc").write_text(probe_source(seconds))
        with patch.object(stop, "HERE", work):
            prefix = stop.compile_probe(binary)
        seed = stop.test_pcm.seed_session(work, prefix / "bin", stop.test_pcm.reference_audio()["24"])
        job = work / "capture"
        session = job / "Base"
        original = make_fixture(seed, session, seconds)
        target = seconds * RATE
        print(f"Dummy · {seconds} с · {RATE} Гц", flush=True)
        cmd = [binary, session, "1", "0", "1", str(target)]  # One take, no warm-up.
        proc = subprocess.run(cmd, cwd=job, env=experiment.isolated_env(job, prefix),
                              text=True, capture_output=True, timeout=seconds + 120)
        if proc.returncode or "[ERROR]" in proc.stdout + proc.stderr:
            raise RuntimeError(proc.stdout + proc.stderr)
        trial, = [s for s in proc.stdout.splitlines() if s.startswith("TRIAL ")]
        row = dict(zip(stop.COLUMNS, map(int, trial.split()[1:]), strict=True))
        frames = row["frames"]
        path = session / "Base.ardour"
        pending = job / "pending.xml"
        if not (target <= frames <= target + 6 * row["block"]):
            raise ValueError(f"Capture length outside expected block tolerance: {row}")
        if (session / "Base.pending").exists() or pending.stat().st_size != row["xml_bytes"]:
            raise ValueError("Unexpected pending state after regular save")
        captured = verify(session, pending, original, row)
        saved = verify(session, path, original, row)
        experiment.verify_regions(captured, saved)
        hashes = audio_hashes(session, saved, frames)
        if len(hashes) != 2:
            raise ValueError("Expected two independent mono WAV captures")

        # Open the saved .ardour in a separate process and a new private profile.
        script = work / "reopen.lua"
        script.write_text("""
assert(load_session(arg[1], 'Base'))
local track = Session:route_by_name('Anna'):to_track()
assert(track:playlist():n_regions() == 2)
assert(Session:save_state('') == 0)
close_session()
print('SPAN_OK')
""")
        log = stop.test_pcm.run(work / "reader", prefix / "bin/ardour9-lua", script, session)
        if "SPAN_OK" not in log.splitlines() or "[ERROR]" in log:
            raise RuntimeError(log)
        restored = verify(session, path, original, row)
        experiment.verify_regions(saved, restored)
        if audio_hashes(session, restored, frames) != hashes:
            raise ValueError("Captured WAV changed during reopen")
        print(f"PASS  {frames} отсчётов на канал ({frames / RATE:.6f} с), блок {row['block']}, "
              "два WAV и временные границы совпали после открытия")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--seconds", type=int, default=60, help="Длительность записи, от 3 до 300 с")
    seconds = parser.parse_args().seconds
    if not 3 <= seconds <= 300:
        parser.error("3 ≤ --seconds ≤ 300")
    repo = stop.REPO
    cache = (repo / "build/c4che/_cache.py").read_text().splitlines()
    prefix = Path(ast.literal_eval(next(line.split(" = ", 1)[1] for line in cache
                                       if line.startswith("PREFIX = ")))).resolve(strict=True)
    backend = prefix / "lib/ardour9/backends"
    dummy = backend / "libdummy_audiobackend.so"
    cmd = ["bwrap", "--die-with-parent", "--unshare-net", "--unshare-pid", "--clearenv"]
    for folder in ("/usr", "/etc", "/bin", "/lib", "/lib64", repo, prefix):
        if Path(folder).is_dir():
            cmd += ["--ro-bind", folder, folder]
    cmd += ["--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp", "--tmpfs", "/run",
            "--tmpfs", backend, "--ro-bind", dummy, dummy, "--chdir", HERE,
            "--setenv", "HOME", "/tmp", "--setenv", "LC_ALL", "C", "--setenv", "PATH", "/usr/bin:/bin",
            "--", "/usr/bin/python3", "-B", "-c",
            "import test_recording_span as span, sys; span.run(int(sys.argv[1]))", str(seconds)]
    subprocess.run(cmd, check=True, timeout=seconds + 450)


if __name__ == "__main__":
    main()
