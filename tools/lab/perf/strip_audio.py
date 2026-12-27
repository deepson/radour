#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Compare --render-strip against saved synthetic Ardour sessions on Linux with Dummy.

Requires bwrap, a configured Waf build with session_utils, and its Studio prefix.
The only compilation is the private observer. No client is needed to verify
AudioTrack::export_stuff against Ardour's regular track-port WAV export.
Use --client PATH for the standalone CLI and --keep-under DIR to retain fixtures.

By default, compare eight static strips. --automated selects twelve AudioTime
gain/trim Play profiles, --pan selects twelve Pannable Play profiles. Both
suites require zero latency preroll and a separate WAV export for each seek.
Ardour reads both endpoints of the automation vector over a complete 4096-frame
cycle. Only the audio delivered to the file is shortened at the final boundary.
Changing the cycle size or cropping a longer render can change the samples.
With --pan --client the runner also checks that invalid XML copies are refused
without leaving an output, after verifying the same serialization unmodified.
"""
import argparse
import ast
import copy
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
PLAY_CONTROLS = {
    "gain-play": ("gain",),
    "trim-play": ("trim",),
    "both-play": ("gain", "trim"),
    "gain-point": ("gain",),
    "trim-point": ("trim",),
    "linear-play": ("gain", "trim"),
    "step-gain": ("gain",),
    "step-trim": ("trim",),
    "spline-play": ("gain", "trim"),
    "late-play": ("gain", "trim"),
    "gain-empty": ("gain",),
    "trim-empty": ("trim",),
}
AUTOMATED = tuple(PLAY_CONTROLS)
PAN = ("pan-mono", "pan-balance", "pan-pair", "pan-position", "pan-width", "pan-empty",
       "pan-point", "pan-late", "pan-levels", "pan-curved", "pan-mono-empty", "pan-balance-empty")
PLAY_CASES = AUTOMATED + PAN
PAN_STEREO = {"pan-pair", "pan-position", "pan-width", "pan-point", "pan-empty", "pan-levels"}
MONO_OUT = {"direct", "trim-point", "step-gain", "gain-empty", "trim-empty"}
MONO_IN = MONO_OUT | {"mono", "gain-point", "pan-mono", "pan-mono-empty", "pan-late"}
PAGE = 4096
FRAMES = 16384
PLAY_RANGES = {"export": (0, FRAMES), "seek": (2817, 12547), "edge": (4089, 8366), "jump": (4096, 8192)}
RANGES = ((0, 1024), (57, 1081), (12514, 13485), (15927, 16157))


def build(root, work, source="strip_audio.cc"):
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
    shutil.copyfile(HERE / source, cpp)
    flags = cache["CXX"] + cache["CXXFLAGS"] + ["-Wno-deprecated-declarations", '-DPACKAGE="libardour"']
    # The observer enters the same bounce scope as Session::write_one_track.
    flags += ["-fno-access-control"]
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


def native_stage(work, prefix, case, stage):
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
    return output


def run_stage(work, prefix, case, stage):
    output = native_stage(work, prefix, case, stage)
    ids = [line.split()[1] for line in output.splitlines() if line.startswith("TRACK ")]
    if len(ids) != 1 or not ids[0].isdigit():
        raise ValueError(f"{case.name} missing unique track id")
    if stage == "render":
        ranges = tuple(tuple(map(int, line.split()[1:])) for line in output.splitlines() if line.startswith("RANGE "))
        if ranges != (tuple(PLAY_RANGES.values()) if case.name in PLAY_CASES else RANGES):
            raise ValueError(f"{case.name} incomplete native ranges")
    if case.name in PLAY_CASES and stage in PLAY_RANGES:
        # Nonzero preroll would change the first block and shift Evoral's grid.
        if output.splitlines().count("LATENCY 0 0 0 0") != 1:
            raise ValueError(f"{case.name} nonzero export latency\n{output}")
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
    begin = 0 if case.name in PLAY_CASES else 13
    end = begin + 16000
    for c in range(channels):
        plane = values[c::channels]
        if case.name == "muted":
            if any(plane):
                raise ValueError("mute leaked audio")
            continue
        if any(plane[:begin]) or any(plane[end:]) or not plane[begin] or not plane[end - 1]:
            raise ValueError(f"{case.name} unexpected region boundaries, channel {c}")
        if case.name == "default":
            # 0 dB trim and fader, center balance. Check the original source
            # read at offset seven directly against the complete unity output.
            source = wave(case / f"Base/interchange/Base/audiofiles/probe{c}.wav", FRAMES, 1)
            raw = b"".join(pcm[i:i+4] for i in range(4*c, len(pcm), channels*4))
            compare("unity source", raw[13*4:16013*4], source[7*4:16007*4], 1, 13)
    if channels == 2 and case.name != "muted":
        centered = case.name in ("pan-empty", "pan-mono-empty")
        if (values[::2] == values[1::2]) != centered:
            raise ValueError(f"{case.name} unexpected channel equality")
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


def components(data):
    return [value for value, in struct.iter_unpack("<f", data)]


def differences(actual, expected):
    """Count changes between deliberately different processing conditions."""
    if len(actual) != len(expected) or not actual:
        raise ValueError("control pass length mismatch")
    left, right = components(actual), components(expected)
    if not all(map(math.isfinite, left)) or not all(map(math.isfinite, right)):
        raise ValueError("nonfinite control pass")
    return sum(a != b for a, b in zip(left, right))


def check_pan_vectors(case, name, count):
    # Re-read by Evoral after each native process cycle. The scratch buffers
    # inside PannerShell now hold coefficients, not raw positions.
    stereo = case.name in PAN_STEREO
    for control in ("position", "width"):
        path = case / f"{name}-{control}.f32"
        if control == "width" and not stereo:
            if path.exists():
                raise ValueError(f"{case.name} unexpectedly consumed width")
            continue
        vector = components(path.read_bytes())
        lower = -1. if control == "width" else 0.
        if len(vector) != count or not all(lower <= value <= 1. for value in vector):
            raise ValueError(f"{path} expected {count} in-range values")
        default = .5 if control == "position" else 0.
        empty = (case.name.endswith("-empty")
                 or case.name == "pan-position" and control == "width"
                 or case.name == "pan-width" and control == "position")
        if empty and set(vector) != {default}:
            raise ValueError(f"{path} empty Play list used a manual value")
        if case.name == "pan-point" and set(vector) != {-.375 if control == "width" else .625}:
            raise ValueError(f"{path} single pan point did not cover entire span")
        if name == "ports" and not empty and case.name != "pan-point":
            if min(vector) == max(vector) or (control == "width" and not min(vector) < 0 < max(vector)):
                raise ValueError(f"{path} missing pan motion")
        if name == "ports" and case.name == "pan-balance":
            if [vector[i] for i in (0, 502, 503, 4094, 4095, 4096)] != [
                    .3125, .3125, .8125, .15625, .1875, .1875]:
                raise ValueError("unexpected balance step at the cycle boundary")


def check_balance_step(case, data):
    # The balance change at 503 is audible immediately. Inputs and gains
    # are exact binary fractions.
    pcm = components(data)
    for channel in (0, 1):
        src = wave(case / f"Base/interchange/Base/audiofiles/probe{channel}.wav", FRAMES, 1)
        samples = components(src)[7:]
        for frame, multipliers in ((502, (1., .625)), (503, (.375, 1.))):
            expected = samples[frame] * .875 * 1.125 * multipliers[channel]
            if pcm[frame * 2 + channel] != expected:
                raise ValueError(f"wrong balance change at frame {frame} channel {channel}")


def check_vectors(case, name, frames):
    # These are the actual vectors consumed by native Amp::run, not a second
    # implementation of the interpolator. Even short tails consume a full cycle.
    count = ((frames + PAGE - 1) // PAGE) * PAGE
    active = []
    for parameter in ("gain", "trim"):
        path = case / f"{name}-{parameter}.f32"
        if not path.exists():
            continue
        vector = components(path.read_bytes())
        if len(vector) != count or not all(map(math.isfinite, vector)):
            raise ValueError(f"{path} expected {count} finite coefficients")
        active.append(parameter)
        if case.name.endswith("-empty") and set(vector) != {1.0}:
            raise ValueError("empty Play list did not select descriptor.normal")
        if case.name.endswith("-point") and set(vector) != {0.375 if parameter == "gain" else 1.125}:
            raise ValueError("single point did not cover entire span")
        if name == "ports" and case.name == "step-gain":
            # 4096 samples spanning the *closed* [0,4096] interval sample
            # the last knot at 4096. The 4095 plateau is skipped on this grid.
            if [vector[i] for i in (0, 502, 503, 4094, 4095, 4096)] != [
                    0.3125, 0.3125, 1.125, 0.25, 1.625, 1.625]:
                raise ValueError("unexpected discrete automation at block boundary")
    if case.name in PAN:
        check_pan_vectors(case, name, count)
        expected = ("gain", "trim") if case.name == "pan-levels" else ()
    else:
        expected = PLAY_CONTROLS[case.name]
    if tuple(active) != expected:
        raise ValueError(f"{case.name} missing automation vectors")


def check_play(case, channels):
    """Compare independent transport starts with their own real port exports."""
    references = {}
    zeros = tails = 0
    stride = 4 * channels
    for stage, (start, end) in PLAY_RANGES.items():
        name = "ports" if stage == "export" else stage
        expected = (case / f"{name}.f32").read_bytes()
        data = wave(case / f"{name}.wav", end - start, channels)
        zeros += compare(f"{case.name} {stage} port export", data, expected, channels, start, bitwise=True)
        references[start, end] = expected
        check_vectors(case, name, end - start)
        if (end - start) % PAGE:
            short = (case / f"{name}-short.f32").read_bytes()
            # The only change is the final vector's end and length.
            prefix = ((end - start) // PAGE) * PAGE * stride
            compare(f"{case.name} {stage} prefix", short[:prefix], expected[:prefix], channels, start, bitwise=True)
            tails += differences(short, expected)
    full = references[0, FRAMES]
    again = (case / "again.f32").read_bytes()
    compare(f"{case.name} Off -> Play seek", again, full, channels, 0, bitwise=True)
    manual = differences((case / "manual.f32").read_bytes(), full)
    smaller = differences((case / "smaller.f32").read_bytes(), full)
    seeks = sum(differences(ref, full[a*stride:b*stride]) for (a, b), ref in references.items() if a)
    steady = case.name.endswith(("-empty", "-point"))
    if not manual or (steady and (smaller or tails or seeks)) or (not steady and not smaller):
        raise ValueError(f"{case.name} inconsistent Play behavior")
    if case.name == "gain-play" and not tails:
        raise ValueError("short-tail negative control failed")
    if case.name == "pan-balance":
        check_balance_step(case, full)
    if case.name in ("gain-empty", "trim-empty", "step-gain"):
        raw = wave(case / "Base/interchange/Base/audiofiles/probe0.wav", FRAMES, 1)
        if case.name.endswith("-empty"):
            compare("empty Play unity", full, raw[7*4:16007*4] + bytes((FRAMES - 16000) * 4), 1, 0, bitwise=True)
        else:
            samples = components(raw)[7:]
            pcm = components(full)
            # Amp applies the previous filtered value, then updates it. The
            # knot at 503 is first audible at 504. A fresh jump resets it.
            jump = components(references[4096, 8192])
            if (pcm[0] != samples[0] * .3125 or pcm[503] != samples[503] * .3125
                    or pcm[504] in (samples[504] * .3125, samples[504] * 1.125)
                    or jump[0] != samples[4096] * 1.625 or jump[0] == pcm[4096]):
                raise ValueError("wrong first sample, step smoothing or seek state")
    print(f"CONTROLS {case.name} changed samples vs manual={manual} vs block1024={smaller} "
          f"vs truncated_tail={tails} vs timeline_slice={seeks}")
    return references, zeros


def client_base(client, case):
    # The client sees no native reference, installed engine, external profile,
    # session outside this case, or writable source. Only WAV output is writable.
    out = case / "client"
    out.mkdir()
    cmd = sandbox(out / "profile")
    cmd += ["--ro-bind", client, "/client", "--ro-bind", case / "Base", "/session/Base",
            "--bind", out, "/output", "--chdir", "/output",
            "--", "/client"]
    return cmd, out


def client_command(client, case, track):
    cmd, out = client_base(client, case)
    return [*cmd, "--render-strip", "/session/Base/Base.ardour", track], out


def render_client(client, case, track, full, channels, references=None):
    cmd, out = client_command(client, case, track)
    stride = channels * 4
    total = zeros = 0
    bitwise = references is not None
    if references is None:
        references = {(a, b): full[a*stride:b*stride] for a, b in (*RANGES, (0, FRAMES))}
    for (start, end), expected in references.items():
        path = out / f"{start}-{end}.wav"
        command = [*cmd, "--out", f"/output/{path.name}", "--range", str(start), str(end)]
        proc = subprocess.run(command, capture_output=True, text=True, timeout=30)
        if proc.returncode:
            raise RuntimeError(f"{case.name} {path.name} client exited {proc.returncode}\n{proc.stdout}\n{proc.stderr}")
        data = wave(path, end - start, channels)
        zeros += compare(f"{case.name} client", data, expected, channels, start, bitwise=bitwise)
        total += len(data) // 4
    return total, zeros


# These are deliberately inconsistent edits of fresh synthetic copies. Never
# ask the native engine to load them or modify a reference session in place.
PAN_REJECTIONS = {
    "pan-mono": ("hidden-width",),
    "pan-balance": ("hidden-width",),
    "pan-pair": ("mixed", "write", "beats", "hidden-elevation", "bad-width", "bad-position",
                 "duplicate-list", "duplicate-automation", "empty-events", "bypass"),
}


def mutate_pan(root, track, fault):
    route = root.find(f"Routes/Route[@id='{track}']")
    pan = route.find("Pannable")
    group = pan.find("Automation")
    lists = {node.get("automation-id"): node for node in group.findall("AutomationList")}
    width = lists["pan-width"]
    position = lists["pan-azimuth"]
    if fault == "hidden-width":
        ET.SubElement(width, "events").text = "a0 0.25\n"
    elif fault == "mixed":
        width.set("state", "Off")
    elif fault == "write":
        position.set("state", "Write")
    elif fault == "beats":
        position.set("time-domain", "BeatTime")
    elif fault == "hidden-elevation":
        ET.SubElement(lists["pan-elevation"], "events").text = "a0 0.75\n"
    elif fault == "bad-width":
        width.find("events").text = "a0 -1.01\n"
    elif fault == "bad-position":
        position.find("events").text = "a0 1.01\n"
    elif fault == "duplicate-list":
        group.append(copy.deepcopy(position))
    elif fault == "duplicate-automation":
        pan.append(copy.deepcopy(group))
    elif fault == "empty-events":
        width.find("events").text = None
    elif fault == "bypass":
        route.find("Processor[@type='main-outs']/PannerShell").set("bypassed", "1")
    else:
        raise ValueError(f"unknown pan fault {fault}")


def check_refusal(result, out, fault):
    leftovers = [path.name for path in out.iterdir() if path.name != "profile"]
    # A launcher failure or a crashing parser must not count as a clean refusal.
    if (result.returncode != 1 or not result.stderr.strip() or "panicked" in result.stderr
            or "bwrap:" in result.stderr or leftovers):
        raise ValueError(f"{fault} expected refusal, exit={result.returncode} files={leftovers}\n{result.stderr}")


def reject_pan(client, case, track, full):
    faults = PAN_REJECTIONS.get(case.name, ())
    if not faults:
        return 0
    source = case / "Base"
    for fault in ("control", *faults):
        test = case / "checks" / fault
        tree = ET.parse(source / "Base.ardour")
        if fault != "control":
            mutate_pan(tree.getroot(), track, fault)
        shutil.copytree(source, test / "Base")
        tree.write(test / "Base/Base.ardour", encoding="utf-8", xml_declaration=True)
        cmd, out = client_command(client, test, track)
        result = subprocess.run([*cmd, "--out", "/output/test.wav", "--range", "0", str(FRAMES)],
                                capture_output=True, text=True, timeout=30)
        if fault == "control":
            # Roundtrip the identical XML through the same serializer first.
            if result.returncode:
                raise RuntimeError(f"{case.name} reserialized control failed\n{result.stderr}")
            compare("reserialized control", wave(out / "test.wav", FRAMES), full, 2, 0, bitwise=True)
        else:
            check_refusal(result, out, fault)
    return len(faults)


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def run(root, work, client, compile_only, automated, pan):
    print(f"workspace={work}", flush=True)
    prefix = build(root, work)
    revision = root / "REVISION.local"
    rev = (revision.read_text().strip() if revision.is_file()
           else subprocess.check_output(["git", "-C", root, "rev-parse", "HEAD"], text=True).strip())
    print(f"Waf revision={rev} via={revision.name if revision.is_file() else 'git'} "
          f"cache_sha256={digest(root / 'build/c4che/_cache.py')}")
    print(f"libardour_sha256={digest(work / 'libardour.so.3')}")
    print(f"libevoral_sha256={digest(prefix / 'lib/ardour9/libevoral.so')}")
    for name in ("libpan1in2out", "libpanbalance", "libpan2in2out"):
        print(f"{name}_sha256={digest(prefix / 'lib/ardour9/panners' / (name + '.so'))}")
    if compile_only:
        return
    cases = PAN if pan else (AUTOMATED if automated else CASES)
    automated = automated or pan
    ranges = tuple(PLAY_RANGES.values()) if automated else (*RANGES, (0, FRAMES))
    print(f"XML 7003 Dummy 48000 Hz block={PAGE if automated else 1024} track=1 region=1 inserts=0 "
          "bounce_warmup=8 repeats=1 discarded=0")
    print(f"ranges={ranges} client={client or 'skipped'}", flush=True)
    native_samples = export_samples = native_zeros = client_samples = client_zeros = 0
    refused = 0
    inputs = {}
    for name in cases:
        case = work / name
        case.mkdir()
        (case / ".strip-audio-synthetic").touch()
        track = run_stage(work, prefix, case, "create")
        snapshot = case / "Base/Base.ardour"
        xml = ET.parse(snapshot).getroot()
        if xml.get("version") != "7003" or xml.find(f"Routes/Route[@id='{track}']") is None:
            raise ValueError(f"{name} missing track {track} in XML 7003")
        sources = list((case / "Base/interchange/Base/audiofiles").glob("probe*.wav"))
        if len(sources) != (1 if name in MONO_IN else 2):
            raise ValueError(f"{name} unexpected source count")
        # In particular, "muted" must have the same audible source as "balance".
        for path in sources:
            raw = wave(path, FRAMES, 1)
            if raw != inputs.setdefault(path.name, raw):
                raise ValueError(f"{name} source signal changed: {path.name}")
        original = {p: digest(p) for p in (snapshot, *sources)}
        for stage in (("render", *PLAY_RANGES) if automated else ("render", "export")):
            if run_stage(work, prefix, case, stage) != track:
                raise ValueError(f"{name} changed track id")
        channels = 1 if name in MONO_OUT else 2
        references = None
        if automated:
            references, zeros = check_play(case, channels)
            full = references[0, FRAMES]
            export_samples += sum(len(data) // 4 for data in references.values())
            native_samples += len(full) // 4
        else:
            full = (case / "timeline.f32").read_bytes()
            native_samples += check_reference(case, full, channels)
            exported = wave(case / "ports.wav", FRAMES, channels)
            zeros = compare(f"{name} port export", exported, full, channels, 0)
            export_samples += FRAMES * channels
        peak = check_signal(case, full, channels)
        native_zeros += zeros
        if client:
            count, signed = render_client(client, case, track, full, channels, references)
            client_samples += count
            client_zeros += signed
            if pan:
                refused += reject_pan(client, case, track, full)
        if any(digest(path) != value for path, value in original.items()):
            raise ValueError(f"{name} session or PCM source changed")
        print(f"PASS {name} track={track} channels={channels} peak={peak:.9g} "
              f"export_signed_zero={zeros} PCM_SHA256={hashlib.sha256(full).hexdigest()}", flush=True)
    label = "Play/Off/Play" if automated else "continuous/whole/split"
    agreement = "bit-identical" if automated else "exact"
    print(f"PASS {len(cases)} Waf sessions, {native_samples} bit-identical {label} samples, "
          f"{export_samples} {agreement} port export samples ({native_zeros} signed zeros)")
    if client:
        print(f"PASS {len(cases) * len(ranges)} client WAVs, {client_samples} {agreement} samples "
              f"({client_zeros} signed zeros)")
        if pan:
            print(f"PASS {refused} inconsistent pan XMLs refused with no output, "
                  f"{len(PAN_REJECTIONS)} reserialized controls bit-identical")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--build-root", type=Path, default=HERE.parents[2], help="configured Waf checkout")
    parser.add_argument("--keep-under", type=Path, help="retain the new workspace here for inspection")
    suite = parser.add_mutually_exclusive_group()
    suite.add_argument("--automated", action="store_true", help="run gain/trim Play profiles on 4096-frame cycles")
    suite.add_argument("--pan", action="store_true", help="run panner Play profiles on 4096-frame cycles")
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
        run(root, work, client, args.compile_only, args.automated, args.pan)
    else:
        with tempfile.TemporaryDirectory(prefix="strip-audio-") as directory:
            run(root, Path(directory), client, args.compile_only, args.automated, args.pan)


if __name__ == "__main__":
    main()
