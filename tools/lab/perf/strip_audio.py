#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Compare --render-strip against saved synthetic Ardour sessions on Linux with Dummy.

Requires bwrap, a configured Waf build with session_utils, and its Studio prefix.
The only compilation is the private observer. No client is needed to verify
AudioTrack::export_stuff against Ardour's regular track-port WAV export.
Use --client PATH for the standalone CLI and --keep-under DIR to retain fixtures.
"""
import argparse
import ast
import hashlib
import math
import os
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET

HERE = Path(__file__).resolve().parent
CASES = ("mono", "balance", "width", "muted", "decimal", "default", "bypass", "direct")
FRAMES = 16384
RANGES = ((0, 1024), (57, 1081), (12514, 13485), (15927, 16157))


def build(root, work):
    # Same read-only Waf tree and restricted namespace as record_guard.py.
    cache = {}
    for line in (root / "build/c4che/_cache.py").read_text().splitlines():
        key, _, value = line.partition(" = ")
        if key in ("CXX", "CXXFLAGS", "DEFINES", "PREFIX") or key.startswith("INCLUDES_"):
            cache[key] = ast.literal_eval(value)
    flags = [opt for opt in cache["CXXFLAGS"] if opt.startswith(("-O", "-std=", "-march=", "-flto"))
             or opt in ("-DNDEBUG", "-ffast-math", "-fno-fast-math")]
    print("Waf CXX", *cache["CXX"], *flags, flush=True)
    prefix = Path(cache["PREFIX"])
    lib = prefix / "lib/ardour9"
    shutil.copyfile(root / "build/libs/ardour/libardour.so.3", work / "libardour.so.3")
    cpp = work / "native.cc"
    shutil.copyfile(HERE / "strip_audio.cc", cpp)
    flags = cache["CXX"] + cache["CXXFLAGS"] + ["-Wno-deprecated-declarations", '-DPACKAGE="libardour"']
    flags += ["-D" + d for d in cache["DEFINES"]]
    inc = ["libs/ctrl-interface/control_protocol", "session_utils", "libs",
           "build/libs", "libs/ardour", "build/libs/ardour", "libs/pbd", "build/libs/pbd"]
    for folder in ("libs", "libs/tk"):
        inc.extend(str(p.relative_to(root)) for p in (root / folder).iterdir() if p.is_dir())
    for key, value in cache.items():
        if key.startswith("INCLUDES_"):
            inc.extend(value)
    flags += ["-I" + str(root / p) for p in dict.fromkeys(inc)]
    libs = ["-L" + str(lib), "-Wl,-rpath-link," + str(lib), "-lpbd", "-levoral", "-ltemporal", "-lmidipp"]
    libs += subprocess.check_output(["pkg-config", "--libs", "glibmm-2.4", "giomm-2.4", "libxml-2.0"],
                                    text=True).split()
    native = [cpp, root / "build/session_utils/common.cc.1.o", work / "libardour.so.3"]
    env = dict(os.environ, TMPDIR=str(work))
    subprocess.run(flags + native + libs + ["-o", work / "native"], cwd=work, env=env, check=True)
    return prefix


def sandbox(profile):
    profile.mkdir()
    command = ["bwrap", "--unshare-net", "--unshare-pid", "--die-with-parent", "--new-session",
               "--clearenv", "--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp", "--tmpfs", "/run"]
    for location in ("/usr", "/etc", "/bin", "/lib", "/lib64"):
        if Path(location).exists():
            command += ["--ro-bind", location, location]
    command += ["--bind", profile, "/profile"]
    env = {"PATH": "/usr/bin:/bin", "LC_ALL": "C", "TZ": "UTC"}
    for key in ("HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_DATA_HOME", "XDG_STATE_HOME",
                "XDG_RUNTIME_DIR", "TMPDIR", "LADSPA_PATH", "LXVST_PATH", "VST_PATH", "VST3_PATH"):
        (profile / key).mkdir(mode=0o700)
        env[key] = Path("/profile") / key
    for key, value in env.items():
        command += ["--setenv", key, value]
    return command


def run_stage(work, prefix, case, stage):
    profile = case / f"profile-{stage}"
    command = sandbox(profile)
    lib = prefix / "lib/ardour9"
    inside = Path("/studio/lib/ardour9")
    command += ["--ro-bind", prefix, "/studio", "--tmpfs", inside / "backends", "--tmpfs", inside / "LV2"]
    for rel in ("backends/libdummy_audiobackend.so", "LV2/reasonablesynth.lv2"):
        command += ["--ro-bind", lib / rel, inside / rel]
    command += ["--ro-bind", work / "libardour.so.3", "/engine/libardour.so.3",
                "--ro-bind", work / "native", "/probe", "--bind", case, "/job", "--chdir", "/job"]
    env = {"LD_LIBRARY_PATH": f"/engine:{inside}",
           "ARDOUR_DLL_PATH": inside, "ARDOUR_BACKEND_PATH": inside / "backends", "ARDOUR_NO_PATCHFILES": "1",
           "ARDOUR_CONFIG_PATH": "/studio/etc/ardour9", "ARDOUR_DATA_PATH": "/studio/share/ardour9",
           "ARDOUR_PANNER_PATH": inside / "panners", "LV2_PATH": inside / "LV2"}
    for key, value in env.items():
        command += ["--setenv", key, value]
    command += ["--", "/probe", stage, case.name]
    log = profile / "log.txt"
    with log.open("w") as stream:
        result = subprocess.run(command, timeout=35, stdout=stream, stderr=subprocess.STDOUT)
    output = log.read_text()
    if result.returncode or output.splitlines().count(f"PASS {stage}") != 1 or "[ERROR]" in output:
        raise RuntimeError(f"{case.name} {stage} exited with {result.returncode}\n{output}")
    ids = [line.split()[1] for line in output.splitlines() if line.startswith("TRACK ")]
    if len(ids) != 1 or not ids[0].isdigit():
        raise ValueError(f"{case.name} missing unique track id")
    if stage == "render":
        ranges = tuple(tuple(map(int, line.split()[1:])) for line in output.splitlines() if line.startswith("RANGE "))
        if ranges != RANGES:
            raise ValueError(f"{case.name} incomplete native ranges")
    return ids[0]


def wave(path, frames, channels=2):
    """Check all RIFF lengths including word padding. No sample conversion."""
    stride = 4 * channels
    if path.stat().st_size > frames * stride + 1024 * 1024:
        raise ValueError(f"{path} oversized WAV")
    wav = path.read_bytes()
    if (wav[:4] != b"RIFF" or wav[8:12] != b"WAVE"
            or struct.unpack_from("<I", wav, 4)[0] + 8 != len(wav)):
        raise ValueError(f"{path} invalid RIFF size or signature")
    pos = 12
    fmt = False
    data = None
    while pos < len(wav):
        if pos + 8 > len(wav):
            raise ValueError(f"{path} short chunk header")
        tag, size = struct.unpack_from("<4sI", wav, pos)
        pos += 8
        end = pos + size
        if end + (size & 1) > len(wav):
            raise ValueError(f"{path} short chunk or missing pad")
        if tag == b"fmt ":
            if fmt or size < 16:
                raise ValueError(f"{path} invalid fmt")
            code, count, rate, byte_rate, align, bits = struct.unpack_from("<HHIIHH", wav, pos)
            if code == 0xfffe:
                # KSDATAFORMAT_SUBTYPE_IEEE_FLOAT
                guid = bytes.fromhex("0300000000001000800000aa00389b71")
                if (size != 40 or struct.unpack_from("<HH", wav, pos + 16) != (22, 32)
                        or struct.unpack_from("<I", wav, pos + 20)[0] not in (0, 4 if channels == 1 else 3)
                        or wav[pos+24:pos+40] != guid):
                    raise ValueError(f"{path} invalid extensible float WAV")
            elif code != 3 or (size != 16 and (size != 18 or wav[pos+16:end] != bytes(2))):
                raise ValueError(f"{path} expected IEEE float")
            if (count, rate, byte_rate, align, bits) != (channels, 48000, 48000 * stride, stride, 32):
                raise ValueError(f"{path} wrong format")
            fmt = True
        elif tag == b"data":
            if not fmt or data is not None or size != frames * stride:
                raise ValueError(f"{path} wrong data chunk")
            data = wav[pos:end]
        pos = end + (size & 1)
    if data is None:
        raise ValueError(f"{path} missing data")
    return data


def compare(label, actual, expected, channels, start, *, bitwise=False):
    """Report the first unequal frame, counting signed zero separately on export."""
    if len(actual) != len(expected) or len(actual) % (channels * 4):
        raise ValueError(f"{label} byte count={len(actual)}, expected={len(expected)}")
    zeros = 0
    for i, ((a,), (b,)) in enumerate(zip(struct.iter_unpack("<f", actual), struct.iter_unpack("<f", expected))):
        if not math.isfinite(a) or not math.isfinite(b) or a != b:
            raise ValueError(f"{label} frame={start + i // channels} channel={i % channels} "
                             f"actual={a} expected={b}")
        if a == 0.0 and math.copysign(1, a) != math.copysign(1, b):
            if bitwise:
                raise ValueError(f"{label} signed zero frame={start + i // channels} channel={i % channels}")
            zeros += 1
    return zeros


def check_signal(case, pcm, channels):
    """A disagreement cannot hide behind two broken, identically silent paths."""
    values = [value for value, in struct.iter_unpack("<f", pcm)]
    if not all(map(math.isfinite, values)) or len(values) != FRAMES * channels:
        raise ValueError(f"{case.name} invalid PCM")
    for c in range(channels):
        plane = values[c::channels]
        if case.name == "muted":
            if any(plane):
                raise ValueError("mute leaked audio")
            continue
        if any(plane[:13]) or any(plane[16013:]) or not plane[13] or not plane[16012]:
            raise ValueError(f"{case.name} unexpected region boundaries, channel {c}")
        if case.name == "default":
            # 0 dB trim and fader, center balance. Check the original source
            # read at offset seven directly against the complete unity output.
            source = wave(case / f"Base/interchange/Base/audiofiles/probe{c}.wav", FRAMES, 1)
            raw = b"".join(pcm[i:i+4] for i in range(4*c, len(pcm), channels*4))
            compare("unity source", raw[13*4:16013*4], source[7*4:16007*4], 1, 13)
    if channels == 2 and case.name != "muted" and values[::2] == values[1::2]:
        raise ValueError(f"{case.name} duplicate channels")
    peak = max(map(abs, values))
    if case.name == "bypass" and peak <= 1:
        raise ValueError("float headroom lost")
    return peak


def check_reference(case, full, channels):
    whole = (case / "whole.f32").read_bytes()
    split = (case / "split.f32").read_bytes()
    stride = channels * 4
    expected = sum(end - start for start, end in RANGES) * stride
    if len(whole) != expected or len(split) != expected:
        raise ValueError(f"{case.name} wrong native bounce length")
    offset = 0
    for start, end in RANGES:
        next_offset = offset + (end - start) * stride
        data = whole[offset:next_offset]
        compare(f"{case.name} split", split[offset:next_offset], data, channels, start, bitwise=True)
        compare(f"{case.name} continuous", full[start*stride:end*stride], data, channels, start, bitwise=True)
        offset = next_offset
    return expected // 4


def render_client(client, case, track, full, channels):
    # The client sees no native reference, installed engine, external profile,
    # session outside this case, or writable source. Only WAV output is writable.
    out = case / "client"
    out.mkdir()
    cmd = sandbox(out / "profile")
    cmd += ["--ro-bind", client, "/client", "--ro-bind", case / "Base", "/session/Base",
            "--bind", out, "/output", "--chdir", "/output",
            "--", "/client", "--render-strip", "/session/Base/Base.ardour", track]
    stride = channels * 4
    total = zeros = 0
    for start, end in (*RANGES, (0, FRAMES)):
        path = out / f"{start}-{end}.wav"
        command = [*cmd, "--out", f"/output/{path.name}", "--range", str(start), str(end)]
        proc = subprocess.run(command, capture_output=True, text=True, timeout=30)
        if proc.returncode:
            raise RuntimeError(f"{case.name} {path.name} client exited {proc.returncode}\n{proc.stdout}\n{proc.stderr}")
        data = wave(path, end - start, channels)
        zeros += compare(f"{case.name} client", data, full[start*stride:end*stride], channels, start)
        total += len(data) // 4
    return total, zeros


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def run(root, work, client, compile_only):
    print(f"workspace={work}", flush=True)
    prefix = build(root, work)
    rev = subprocess.check_output(["git", "-C", root, "rev-parse", "HEAD"], text=True).strip()
    print(f"Waf checkout={rev} cache_sha256={digest(root / 'build/c4che/_cache.py')}")
    print(f"libardour_sha256={digest(work / 'libardour.so.3')}")
    for name in ("libpan1in2out", "libpanbalance", "libpan2in2out"):
        print(f"{name}_sha256={digest(prefix / 'lib/ardour9/panners' / (name + '.so'))}")
    if compile_only:
        return
    print("XML 7003 Dummy 48000 Hz block=1024 track=1 region=1 inserts=0 "
          "bounce_warmup=8 repeats=1 discarded=0")
    print(f"ranges={RANGES} full=[0,{FRAMES}) client={client or 'skipped'}", flush=True)
    native_samples = export_samples = native_zeros = client_samples = client_zeros = 0
    inputs = {}
    for name in CASES:
        case = work / name
        case.mkdir()
        (case / ".strip-audio-synthetic").touch()
        track = run_stage(work, prefix, case, "create")
        snapshot = case / "Base/Base.ardour"
        xml = ET.parse(snapshot).getroot()
        if xml.get("version") != "7003" or xml.find(f"Routes/Route[@id='{track}']") is None:
            raise ValueError(f"{name} missing track {track} in XML 7003")
        sources = list((case / "Base/interchange/Base/audiofiles").glob("probe*.wav"))
        if len(sources) != (1 if name in ("mono", "direct") else 2):
            raise ValueError(f"{name} unexpected source count")
        # In particular, "muted" must have the same audible source as "balance".
        for path in sources:
            raw = wave(path, FRAMES, 1)
            if raw != inputs.setdefault(path.name, raw):
                raise ValueError(f"{name} source signal changed: {path.name}")
        original = {p: digest(p) for p in (snapshot, *sources)}
        for stage in ("render", "export"):
            if run_stage(work, prefix, case, stage) != track:
                raise ValueError(f"{name} changed track id")
        channels = 1 if name == "direct" else 2
        full = (case / "timeline.f32").read_bytes()
        peak = check_signal(case, full, channels)
        native_samples += check_reference(case, full, channels)
        exported = wave(case / "ports.wav", FRAMES, channels)
        zeros = compare(f"{name} port export", exported, full, channels, 0)
        export_samples += FRAMES * channels
        native_zeros += zeros
        if client:
            count, signed = render_client(client, case, track, full, channels)
            client_samples += count
            client_zeros += signed
        if any(digest(path) != value for path, value in original.items()):
            raise ValueError(f"{name} session or PCM source changed")
        print(f"PASS {name} track={track} channels={channels} peak={peak:.9g} "
              f"export_signed_zero={zeros} PCM_SHA256={hashlib.sha256(full).hexdigest()}", flush=True)
    print(f"PASS {len(CASES)} Waf sessions, {native_samples} bit-identical continuous/whole/split samples, "
          f"{export_samples} exact port export samples ({native_zeros} signed zeros)")
    if client:
        print(f"PASS {len(CASES) * (len(RANGES) + 1)} client WAVs, {client_samples} exact samples "
              f"({client_zeros} signed zeros)")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--build-root", type=Path, default=HERE.parents[2], help="configured Waf checkout")
    parser.add_argument("--keep-under", type=Path, help="retain the new workspace here for inspection")
    action = parser.add_mutually_exclusive_group()
    action.add_argument("--client", type=Path, help="also compare this executable's --render-strip WAVs")
    action.add_argument("--compile-only", action="store_true", help="only compile the standalone observer")
    args = parser.parse_args()
    if sys.byteorder != "little":
        parser.error("this native f32 probe requires a little-endian host")
    root = args.build_root.resolve(strict=True)
    client = args.client.resolve(strict=True) if args.client else None
    if client and (not client.is_file() or not os.access(client, os.X_OK)):
        parser.error("--client must be an executable file")
    if args.keep_under:
        work = Path(tempfile.mkdtemp(prefix="strip-audio-", dir=args.keep_under.resolve(strict=True)))
        run(root, work, client, args.compile_only)
    else:
        with tempfile.TemporaryDirectory(prefix="strip-audio-") as directory:
            run(root, Path(directory), client, args.compile_only)


if __name__ == "__main__":
    main()
