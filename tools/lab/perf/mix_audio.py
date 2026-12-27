#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Check --render-mix against reopened Ardour 7003 exports on Linux with Dummy.

Requires the same configured Waf checkout, Studio prefix and bwrap as
strip_audio.py. Only the private observer is compiled. Seven synthetic
sessions exercise internal main outputs, not the live hardware mix. All
observations are from ordinary float WAV port exports made after reopening.
With --client, the CLI sees only each session, never the reference outputs.
"""
import argparse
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

import strip_audio as lab

CASES = ("direct", "reordered", "bus", "mono", "bridge", "muted", "play")
TRACKS = ("Zinc", "Amber", "Moss", "Quiet", "Away")
RANGES = {"whole": (0, 16384), "again": (0, 16384), "seek": (2817, 12547), "tail": (12283, 16311)}
FLOAT = struct.Struct("<f")


def f32(value):
    return FLOAT.unpack(FLOAT.pack(value))[0]


def pack(values):
    return struct.pack(f"<{len(values)}f", *values)


def exact(label, actual, expected, channels, start):
    """Report all changed samples, including sign changes of zero."""
    if len(actual) != len(expected) or not actual or len(actual) % (channels * 4):
        raise ValueError(f"{label} bad PCM lengths {len(actual)}/{len(expected)}")
    numeric = zeros = 0
    peak = 0.
    first = None
    for i, ((a,), (b,)) in enumerate(zip(struct.iter_unpack("<f", actual), struct.iter_unpack("<f", expected))):
        if not math.isfinite(a) or not math.isfinite(b):
            raise ValueError(f"{label} nonfinite at frame {start + i // channels} channel {i % channels}")
        if a != b:
            numeric += 1
            peak = max(peak, abs(a - b))
        elif a == 0. and math.copysign(1., a) != math.copysign(1., b):
            zeros += 1
        else:
            continue
        if first is None:
            first = (start + i // channels, i % channels, a, b)
    if first:
        frame, channel, a, b = first
        raise ValueError(f"{label} changed={numeric} signed_zero={zeros} max_abs={peak:.9g} "
                         f"first frame={frame} channel={channel} actual={a} expected={b}")
    return len(actual) // 4


def widths(kind):
    n = 1 if kind == "mono" else 2
    buses = {"Master": 2}
    if kind not in ("direct", "reordered"):
        buses["Group"] = n
    if kind == "bridge":
        buses["Bridge"] = 2
    return buses, {**buses, **{name + "-in": size for name, size in buses.items()},
                   **{name: n if name != "Away" else 2 for name in TRACKS}}


def signature(case):
    base = case / "Base"
    sources = base / "interchange/Base/audiofiles"
    return {path.name: lab.digest(path) for path in (base / "Base.ardour", *sources.iterdir())}


def session(case):
    xml = ET.parse(case / "Base/Base.ardour").getroot()
    buses, _ = widths(case.name)
    tracks = list(TRACKS)
    if case.name == "reordered":
        tracks[0], tracks[2] = tracks[2], tracks[0]
    routes = xml.findall("Routes/Route")
    order = ["Master", *tracks, *list(buses)[1:]]
    if (xml.get("version") != "7003" or xml.get("sample-rate") != "48000"
            or [r.get("name") for r in routes] != order):
        raise ValueError(f"{case.name} unexpected session format or route order")
    ids = {r.get("name"): r.get("id") for r in routes}
    if len(set(ids.values())) != len(routes) or not all(item and item.isdigit() for item in ids.values()):
        raise ValueError(f"{case.name} bad route IDs")
    original = signature(case)
    mono = TRACKS[:4] if case.name == "mono" else ("Zinc",)
    names = {f"{t}{i}.wav" for t in TRACKS for i in range(1 if t in mono else 2)}
    if set(original) != names | {"Base.ardour"}:
        raise ValueError(f"{case.name} unexpected synthetic sources")
    return ids, original


def reorder(case):
    # Control on a private copy. Preserve IDs, channel order, PresentationInfo
    # and Connection order. Only interchange the two named Route children.
    shutil.copytree(case.parent / "direct/Base", case / "Base")
    path = case / "Base/Base.ardour"
    tree = ET.parse(path)
    routes = tree.find("Routes")
    if [r.get("name") for r in routes] != ["Master", *TRACKS]:
        raise ValueError("unexpected route order in source")
    routes[1], routes[3] = routes[3], routes[1]
    tree.write(path, encoding="utf-8", xml_declaration=True)


def check_log(log, stage, ids, channels):
    expected = {f"OUTPUT {stage}-{name} {ids[name.removesuffix('-in')]} {count} 0"
                for name, count in channels.items()}
    lines = log.splitlines()
    actual = [line for line in lines if line.startswith("OUTPUT ")]
    if (len(actual) != len(expected) or set(actual) != expected or lines.count("LATENCY 0 0 0") != 1
            or sum(line in ("VOLUME 0 1 1", "VOLUME 1 1 1") for line in lines) != 1):
        raise ValueError(f"{stage} unexpected output, delay or master volume\n{log}")


def mix(rows):
    """Mirror Dummy's first-port copy and sequential f32 addition."""
    result = list(rows[0])
    for row in rows[1:]:
        if len(result) != len(row):
            raise ValueError("different port lengths")
        for i, value in enumerate(row):
            result[i] = f32(result[i] + value)
    return result


def feeder(data, count, order, bridge=False, reverse=False):
    channels = []
    for c in range(count):
        sources = []
        for route in order:
            pins = (c,)
            if bridge and route == "Amber" and c == 0:
                pins = (1, 0) if reverse else (0, 1)
            sources.extend(data[route][pin::count] for pin in pins)
        channels.append(mix(sources))
    return [v for frame in zip(*channels) for v in frame]


def changed(label, actual, alternative):
    if len(actual) != len(alternative):
        raise ValueError(f"{label} bad control length")
    errors = [abs(a - b) for a, b in zip(actual, alternative) if a != b]
    if not errors:
        raise ValueError(f"{label} did not distinguish the wrong summation order")
    print(f"ORDER {label} changed={len(errors)}/{len(actual)} max_abs={max(errors):.9g}")


def static_gain(row, trim, gain, multipliers):
    # The independently observed export ports contain +0 even after phase
    # inversion of silence. Do not normalize the measured or client bytes.
    return [f32(f32(f32(value * trim) * gain) * multipliers[i % len(multipliers)]) or 0.
            for i, value in enumerate(row)]


def check_ports(kind, stage, pcm):
    """Independent expectations for these specific wiring diagrams."""
    start = RANGES[stage][0]
    data = {name: lab.components(raw) for name, raw in pcm.items()}
    buses, channels = widths(kind)
    label = f"{kind} {stage}"

    def verify(name, expected):
        return exact(f"{label} {name}", pcm[name], pack(expected), channels[name], start)

    if not all(math.isfinite(value) for row in data.values() for value in row):
        raise ValueError(f"{label} nonfinite port data")
    if any(data["Quiet"]) or not all(any(data[t]) for t in ("Zinc", "Amber", "Moss", "Away")):
        raise ValueError(f"{label} missing audible feeder or mute leak")
    if stage == "whole":
        # The disconnected Away is deliberately audible and ends last. The
        # active material starts and ends at known, distinct sample positions.
        for seed, name in enumerate(TRACKS, 1):
            if name == "Quiet":
                continue
            n = channels[name]
            first, end = 11 * seed * n, (11 * seed + 16000) * n
            row = data[name]
            if any(row[:first]) or any(row[end:]) or not any(row[first:first + n]) or not any(row[end - n:end]):
                raise ValueError(f"{label} wrong boundaries for {name}")

    order = TRACKS[:4] if kind != "reordered" else ("Moss", "Amber", "Zinc", "Quiet")
    target = "Group" if "Group" in buses else "Master"
    count = buses[target]
    total = feeder(data, count, order, kind == "bridge")
    sums = verify(target + "-in", total)
    if stage == "whole":
        if kind == "bridge":
            changed("bridge swapped channel order", total, feeder(data, count, order, True, True))
        elif kind == "reordered":
            changed("reordered sorted by ID", total, feeder(data, count, TRACKS[:4]))
        else:
            changed(f"{kind} sorted by name", total, feeder(data, count, sorted(order)))

    if target == "Master":
        verify("Master", total)
        return sums

    if kind == "muted":
        verify("Group", [0.] * len(total))
    elif kind != "play":
        verify("Group", static_gain(total, .875, 1.125, (-1.,) if count == 1 else (.75, -1.)))

    if kind == "bridge":
        # Two separate paths reconverge here and again at Master.
        bridge = mix([data["Zinc"], data["Group"]])
        sums += verify("Bridge-in", bridge)
        verify("Bridge", static_gain(bridge, 1., .8125, (1.,)))
        main = mix([data["Moss"], data["Bridge"]])
    elif kind == "mono":
        main = [v for value in data["Group"] for v in (value, value)]
    elif kind == "muted":
        main = mix([data["Zinc"], data["Group"]])
    else:
        main = data["Group"]
    sums += verify("Master-in", main)
    if kind != "play":
        verify("Master", static_gain(main, 1.25, .75, (-1., 1.)))
    return sums


def references(case, ids, logs):
    buses, channels = widths(case.name)
    samples = repeats = 0
    whole = {}
    refs = {}
    for stage, (start, end) in RANGES.items():
        check_log(logs[stage], stage, ids, channels)
        pcm = {name: lab.wave(case / f"{stage}-{name}.wav", end - start, n) for name, n in channels.items()}
        samples += check_ports(case.name, stage, pcm)
        if stage == "whole":
            whole = pcm
        elif stage == "again":
            for name, raw in pcm.items():
                repeats += exact(f"{case.name} reopen {name}", raw, whole[name], channels[name], start)
            continue
        else:
            for name, n in buses.items():
                raw = pcm[name]
                sliced = whole[name][start * n * 4:end * n * 4]
                if case.name == "play":
                    if not lab.differences(raw, sliced):
                        raise ValueError(f"{stage} stale automation on {name}")
                else:
                    exact(f"{case.name} {stage} {name}", raw, sliced, n, start)
        for name, n in buses.items():
            refs[name, start, end] = pcm[name]
    return refs, samples, repeats


def render_client(client, case, ids, refs):
    cmd, out = lab.client_base(client, case)
    buses, _ = widths(case.name)
    samples = 0
    for (name, start, end), expected in refs.items():
        path = out / f"{name}-{start}-{end}.wav"
        command = [*cmd, "--render-mix", "/session/Base/Base.ardour", ids[name],
                   "--out", f"/output/{path.name}", "--range", str(start), str(end)]
        proc = subprocess.run(command, capture_output=True, text=True, timeout=30)
        if proc.returncode:
            raise RuntimeError(f"{case.name} {path.name} client exited {proc.returncode}\n{proc.stdout}\n{proc.stderr}")
        actual = lab.wave(path, end - start, buses[name])
        samples += exact(f"{case.name} client {name}", actual, expected, buses[name], start)
    return samples


def run(root, work, client):
    print(f"workspace={work}", flush=True)
    prefix = lab.build(root, work, "mix_audio.cc")
    revision = root / "REVISION.local"
    rev = (revision.read_text().strip() if revision.is_file()
           else subprocess.check_output(["git", "-C", root, "rev-parse", "HEAD"], text=True).strip())
    print(f"Waf revision={rev} cache_sha256={lab.digest(root / 'build/c4che/_cache.py')}")
    print(f"libardour_sha256={lab.digest(work / 'libardour.so.3')}")
    lib = prefix / "lib/ardour9"
    for path in ("backends/libdummy_audiobackend.so", "libevoral.so", "panners/libpan1in2out.so",
                 "panners/libpanbalance.so", "panners/libpan2in2out.so"):
        print(f"{path}_sha256={lab.digest(lib / path)}")
    print("XML 7003 Dummy 48000 Hz block=4096 tracks=5 regions=5 inserts=0 warmup=0 repeats=2 discarded=0")
    print(f"ranges={RANGES} client={client or 'skipped'}", flush=True)
    sums = repeats = samples = wavs = compared = 0
    for kind in CASES:
        case = work / kind
        case.mkdir()
        (case / ".mix-audio-synthetic").touch()
        if kind == "reordered":
            reorder(case)
        else:
            lab.native_stage(work, prefix, case, "create")
        ids, original = session(case)
        logs = {}
        for stage in RANGES:
            logs[stage] = lab.native_stage(work, prefix, case, stage)
            if signature(case) != original:
                raise ValueError(f"{kind} {stage} session or PCM changed")
        refs, summed, repeated = references(case, ids, logs)
        sums += summed
        repeats += repeated
        samples += sum(len(value) // 4 for value in refs.values())
        wavs += len(refs)
        if client:
            compared += render_client(client, case, ids, refs)
            if signature(case) != original:
                raise ValueError(f"{kind} client changed inputs")
        for name in widths(kind)[0]:
            data = refs[(name, *RANGES["whole"])]
            print(f"PASS {kind} {name} id={ids[name]} peak={max(map(abs, lab.components(data))):.9g} "
                  f"PCM_SHA256={hashlib.sha256(data).hexdigest()}", flush=True)
    print(f"PASS {len(CASES)} Waf sessions, {sums} input sums, {repeats} repeat samples, "
          f"{wavs} bus WAVs, {samples} samples, 0 signed zero differences")
    if client:
        if compared != samples:
            raise ValueError("client matrix incomplete")
        print(f"PASS {wavs} client WAVs, {compared} bit-identical samples, 0 signed zero differences")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--build-root", type=Path, default=lab.HERE.parents[2], help="configured Waf checkout")
    parser.add_argument("--keep-under", type=Path, help="retain the new workspace here for inspection")
    parser.add_argument("--client", type=Path, help="also check this executable's --render-mix WAVs")
    args = parser.parse_args()
    if sys.byteorder != "little":
        parser.error("this native f32 probe requires a little-endian host")
    root = args.build_root.resolve(strict=True)
    client = args.client.resolve(strict=True) if args.client else None
    if client and (not client.is_file() or not os.access(client, os.X_OK)):
        parser.error("--client must be an executable file")
    if args.keep_under:
        work = Path(tempfile.mkdtemp(prefix="mix-audio-", dir=args.keep_under.resolve(strict=True)))
        run(root, work, client)
    else:
        with tempfile.TemporaryDirectory(prefix="mix-audio-") as directory:
            run(root, Path(directory), client)


if __name__ == "__main__":
    main()
