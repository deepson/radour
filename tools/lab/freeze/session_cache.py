#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Prove a reversible region-gain bake on a freshly generated Dummy session only."""
import argparse
import contextlib
import hashlib
import json
import math
import os
from pathlib import Path
import re
import secrets
import shutil
import stat
import struct
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET

sys.dont_write_bytecode = True
import freeze
from freeze import accuracy
from safety import (AUDIO, END, TAKES, TICKS, XML, directory, preflight, read_file, require,
                    seal, snapshot, wave_pcm, write_new)


# BEGIN standalone session-cache
REGIONS = "Playlists/Playlist/Region"
FRAMES = 8192
TEMP = Path("/tmp")
CHAIN = "region-gain"
# Only this private worker's seed-gain version is supported.
EXPECTED = {1: struct.unpack("<f", struct.pack("<f", 0.8))[0], 2: 0.5, 401: 0.5, 463: 0.25, 500: 0.5}


def sha(data):
    return hashlib.sha256(data).hexdigest()


def candidates(files):
    """Check the closed seed-gain recipe. This is not a loader for project paths."""
    preflight(files)
    root = ET.fromstring(files[XML])
    require(files.get(XML + ".bak") and root.get("version") == "7003", "Incomplete synthetic snapshot")
    route_tags = {"Route", "PresentationInfo", "Controllable", "IO", "Port", "Connection", "ExtConnection",
                  "MuteMaster", "Automation", "AutomationList", "Pannable", "musical-mode", "Processor",
                  "Triggers", "Trigger", "PannerShell", "Slavable"}
    require(all(e.tag in route_tags for route in root.iter("Route") for e in route.iter()),
            "Unknown route element")
    require(all(p.get("active") == "1" and p.get("user-latency") == p.get("use-user-latency") == "0"
                for p in root.iter("Processor")), "Unapproved processor state")
    require(all(a.get("state") == "Off" for a in root.iter("AutomationList")),
            "Time-dependent automation")
    require(all(s.get("gain") == "1" for s in root.iter("Source")) and
            all(c.get("value") == "1" for c in root.iter("Controllable")
                if c.get("name") in ("gaincontrol", "trimcontrol")), "Unexpected source, trim or fader gain")
    found = {}
    for number, region in enumerate(root.findall(REGIONS), 1):
        require([child.tag for child in region] == ["Envelope", "FadeIn", "InverseFadeIn",
                                                   "FadeOut", "InverseFadeOut"] and
                all([child.tag for child in node] == ["AutomationList"] for node in region) and
                all([e.tag for e in a] == ["events"] for a in region.iter("AutomationList")) and
                region.get("type") == "audio" and region.get("opaque") == "1" and
                region.get("muted") == region.get("envelope-active") == "0" and
                region.get("stretch") == region.get("shift") == "1", "Unsupported region processing")
        gain = float(region.get("scale-amplitude", "nan"))
        require(gain == EXPECTED.get(number, 1.0), "Unapproved constant gain")
        if gain != 1:
            start = int(region.get("length").split("@a")[1]) // TICKS
            found[number] = dict(region=number, name=region.get("name"), start=start, frames=211,
                                 chain=CHAIN, gain=gain)
    require(set(found) == set(EXPECTED), "Missing synthetic gains")
    return found


def select(plan, selected):
    require(selected and list(selected) == sorted(set(selected)) and all(i in plan for i in selected),
            "Select distinct candidate regions in increasing order")
    return [plan[i] for i in selected]


def scale_take(data, gain):
    """Retain the complete source and handles. Multiply in Float32, before the original fades."""
    pcm = wave_pcm(data, FRAMES, 1)
    require(data.endswith(pcm) and 0 < gain < 1, "Unsupported source layout or gain")
    samples = struct.unpack(f"<{FRAMES}f", pcm)
    require(all(map(math.isfinite, samples)), "Non-finite source")
    result = struct.pack(f"<{FRAMES}f", *(s * gain for s in samples))
    baked = data[:-len(pcm)] + result
    require(result != pcm and wave_pcm(baked, FRAMES, 1) == result, "Invalid scaled take")
    return baked


def transform(files, choices, *, control=False):
    """Build new bytes only. The negative control drops gain without rebinding sources."""
    result = files.copy()
    root = ET.fromstring(files[XML])
    regions = root.findall(REGIONS)
    sources = root.find("Sources")
    counter = int(root.attrib["id-counter"])
    used = {int(e.get("id")) for e in root.iter() if e.get("id", "").isdigit()}
    require(counter >= max(used) and counter < 2**63, "Unsafe source ID allocation")
    pairs = {}
    for item in choices:
        region = regions[item["region"] - 1]
        gain = item["gain"]
        require(float(region.attrib["scale-amplitude"]) == gain, "Gain changed")
        region.set("scale-amplitude", "1")
        if control:
            continue
        if gain not in pairs:
            ids = []
            for name in TAKES:
                raw = files[f"{AUDIO}/{name}"]
                key = sha(b"d5-gain-v1\0" + struct.pack("<f", gain) + raw)
                filename = f"d5-{key}.wav"
                path = f"{AUDIO}/{filename}"
                require(path not in result, "Duplicate generated source")
                result[path] = scale_take(raw, gain)
                source = sources.find(f"Source[@name='{name}']")
                counter += 1
                ids.append(str(counter))
                ET.SubElement(sources, "Source", dict(source.attrib, id=str(counter), name=filename))
            pairs[gain] = ids
        for c, sid in enumerate(pairs[gain]):
            for key in ("source", "master-source"):
                region.set(f"{key}-{c}", sid)
    root.set("id-counter", str(counter))
    result[XML] = ET.tostring(root, encoding="utf-8", xml_declaration=True)
    return result


def copy_tree(files, target):
    """Only sealed, internally generated map entries. Never reuse an existing directory."""
    target.mkdir(mode=0o700)
    for name, data in sorted(files.items()):
        rel = Path(name)
        require(not rel.is_absolute() and ".." not in rel.parts and name == rel.as_posix(), "Invalid session path")
        if data is None:
            (target / rel).mkdir(mode=0o700)
        else:
            write_new(target / rel, data)
    check_tree(files, target)


def check_tree(files, target):
    for name, data in files.items():
        if data is not None:
            require(read_file(target / name) == data, "Session or source changed")


def native(job, files, scaled):
    """Only render private clones. A fresh process opens the on-disk XML for each comparison."""
    job.unchanged()
    with tempfile.TemporaryDirectory(dir=job.tmp) as temp:
        folder = Path(temp)
        target = folder / "Fixture"
        copy_tree(files, target)
        report, wav = job.worker(folder, "playlist", 1, 0, -1)
        check_tree(files, target)
        pcm = wave_pcm(wav, END, 2)
        require(report == dict(regions="500", scaled=str(scaled), suffix_blocks="0", pcm=sha(pcm)),
                "Unexpected native playlist, gain count or PCM")
    job.unchanged()
    return pcm


def check_control(before, control, choices):
    require(len(before) == len(control) == END * 8, "Short control PCM")
    changed = 0
    left = 0
    for item in choices:
        start = item["start"] * 8
        end = start + item["frames"] * 8
        require(before[left:start] == control[left:start], "Gain leaked outside selection")
        n = sum(before[i:i + 8] != control[i:i + 8] for i in range(start, end, 8))
        require(n, "Control did not change the selected audio")
        changed += n
        left = end
    require(before[left:] == control[left:], "Gain leaked after selection")
    return changed


@contextlib.contextmanager
def fresh(prefix):
    path = TEMP / (prefix + secrets.token_hex(16))
    path.mkdir(mode=0o700)
    try:
        yield path
    except BaseException:
        shutil.rmtree(path)
        raise


def recover(receipt):
    """Read data only. Never open a previous run's files in Ardour or follow a supplied path."""
    match = re.fullmatch(r"([a-f0-9]{32})\.([a-f0-9]{64})", receipt)
    require(match, "Expected the exact undo receipt")
    nonce, digest = match.groups()
    path = TEMP / ("d5-cache-" + nonce)
    with directory(path) as fd:
        info = os.fstat(fd)
        require(info.st_uid == os.geteuid() and stat.S_IMODE(info.st_mode) == 0o700, "Unsafe result directory")
        require(read_file(path / "receipt", 128) == receipt.encode("ascii"), "Invalid receipt")
        original = snapshot(path / "original/Fixture")
    require(seal(original) == digest, "Saved original changed")
    candidates(original)
    return original


def undo(receipt):
    original = recover(receipt)
    with fresh("d5-restored-") as root:
        target = root / "Fixture"
        copy_tree(original, target)
        require(snapshot(target) == original, "Restoration incomplete")
        return dict(status="restored", original_sha256=seal(original), restored=str(target), byte_exact=True)


def inspect(job):
    job.unchanged()
    plan = candidates(job.files)
    before = native(job, job.files, len(plan))
    return dict(status="ready", fixture="synthetic", backend="Dummy", track="Speaker", regions=500,
                boundary="playlist", candidates=list(plan.values()), pcm_sha256=sha(before),
                original_sha256=job.digest, result=None)


def bake(job, selected):
    job.unchanged()
    plan = candidates(job.files)
    choices = select(plan, selected)
    cached = transform(job.files, choices)
    remaining = len(plan) - len(choices)
    before = native(job, job.files, len(plan))
    control = native(job, transform(job.files, choices, control=True), remaining)
    changed = check_control(before, control, choices)
    after = native(job, cached, remaining)
    errors = accuracy(after, before)
    require(after == before, "Baked playlist does not match the native original")
    with fresh("d5-cache-") as root:
        original = root / "original/Fixture"
        result = root / "cached/Fixture"
        for path, files in ((original, job.files), (result, cached)):
            path.parent.mkdir(mode=0o700)
            copy_tree(files, path)
        receipt = root.name.removeprefix("d5-cache-") + "." + job.digest
        restored = snapshot(original)
        # Only known seed bytes may cross back into the native process.
        require(restored == job.files, "Restored tree differs from the original")
        restored_pcm = native(job, restored, len(plan))
        require(restored_pcm == before, "Restored playlist changed")
        check_tree(cached, result)
        job.unchanged()
        report = dict(status="verified", fixture="synthetic", backend="Dummy", boundary="playlist",
                      chain=CHAIN, selected=list(selected), frames=END, channels=2, rate=48000,
                      original=str(original), cached=str(result), undo_receipt=receipt,
                      original_sha256=job.digest, cached_sha256=seal(cached), restored_sha256=seal(restored),
                      before_pcm=sha(before), after_pcm=sha(after), restored_pcm=sha(restored_pcm),
                      native_bit_exact=True, control_changed_frames=changed, remaining_gains=remaining,
                      new_sources=len(cached) - len(job.files), **errors)
        write_new(root / "report.json", (json.dumps(report, sort_keys=True) + "\n").encode())
        # Publish the receipt last. No failed comparison produces a usable undo token.
        write_new(root / "receipt", receipt.encode("ascii"))
        require(recover(receipt) == job.files, "Published original differs")
        return report


def cache_parser(prog=None):
    parser = argparse.ArgumentParser(prog=prog, description="Reversible gain on synthetic sessions only.",
                                     allow_abbrev=False)
    actions = parser.add_subparsers(dest="action", required=True)
    scan = actions.add_parser("inspect", allow_abbrev=False, help="List constant gains in a new synthetic session")
    apply = actions.add_parser("bake", allow_abbrev=False, help="Verify and retain two new session copies in /tmp")
    apply.add_argument("--chain", required=True, choices=[CHAIN])
    apply.add_argument("--region", type=int, action="append", required=True, help="Candidate number, in order")
    restore = actions.add_parser("undo", allow_abbrev=False, help="Recover the original into a new directory")
    restore.add_argument("--receipt", required=True, help="undo_receipt returned by bake")
    return parser, (scan, apply)


def cache_run(args, make_job):
    try:
        if args.action == "undo":
            report = undo(args.receipt)
        else:
            if args.action == "bake":
                select(EXPECTED, args.region)
            with tempfile.TemporaryDirectory(prefix="d5-freeze-", dir="/tmp") as work:
                job = make_job(Path(work))
                report = inspect(job) if args.action == "inspect" else bake(job, args.region)
        print(json.dumps(report, sort_keys=True))
        return 0
    except (OSError, ValueError, KeyError, ET.ParseError, subprocess.SubprocessError) as error:
        print(f"Refused: {error}", file=sys.stderr)
        return 1

# END standalone session-cache


def main(argv):
    parser, actions = cache_parser()
    for sub in actions:
        sub.add_argument("--build", type=Path, required=True, help="Trusted complete in-tree Linux Waf build")
    args = parser.parse_args(argv)
    return cache_run(args, lambda work: freeze.Job(args.build, work, gain_fixture=True))


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
