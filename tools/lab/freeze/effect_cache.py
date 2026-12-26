#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Reversible ACE prefix on a fresh synthetic session. No input project or plugin paths."""
import argparse
import json
import os
from pathlib import Path
import re
import stat
import struct
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET

sys.dont_write_bytecode = True
import freeze
from freeze import accuracy
from safety import (AUDIO, END, TAKES, TICKS, XML, clone, directory, preflight, read_file, require,
                    seal, snapshot, wave_pcm, write_new)
from session_cache import TEMP, check_tree, copy_tree, fresh, sha


# BEGIN standalone effect-cache
FX_PREFIX = "expander,reverb"
FX_URIS = ["urn:ardour:a-exp#stereo", "urn:ardour:a-reverb", "urn:ardour:a-eq"]
FX_AUDIO = tuple(f"{AUDIO}/d5-prefix-{c}.wav" for c in range(2))
FX_TRACK = "Routes/Route[@name='Speaker']"


def fx_snapshot(folder, baked=False):
    extra = ("instant.xml", *FX_AUDIO) if baked else ("instant.xml",)
    files = snapshot(folder, extra=extra)
    require(all(files.get(name) for name in (*extra, XML + ".bak")), "Incomplete ACE session")
    return files


def fx_validate(files, tail):
    """Recognize the saved synthetic recipe before Ardour can instantiate anything."""
    require(1 <= tail <= 48000 and b"<!" not in files[XML] and b"\0" not in files[XML], "Invalid ACE session")
    doc = ET.fromstring(files[XML])
    track = doc.find(FX_TRACK)
    location = doc.find("Locations/Location")
    require(location is not None and location.get("start") == "a0" and
            location.get("end") == f"a{(END + tail) * TICKS}", "Inexact session range")
    require(track is not None and [p.get("type") for p in track.findall("Processor")] ==
            ["diskwriter", "diskreader", "triggerbox", "polarity", "trim",
             "lv2", "lv2", "lv2", "amp", "meter", "main-outs"], "Send or unexpected processor order")
    require(len(list(doc.iter("Processor"))) == 16 and len(list(doc.iter("lv2"))) == 3,
            "Unexpected nested processor or plugin state")
    require(not any(el.tag.lower() in ("send", "return", "sidechain", "insert", "plugin", "regionfxplugin")
                    for el in doc.iter()), "Sidechain or routing tap")
    require(all(a.get("state") == "Off" for a in doc.iter("AutomationList")), "Active automation")
    plugins = track.findall("Processor[@type='lv2']")
    require([p.get("unique-id") for p in plugins] == FX_URIS, "Unknown or reordered ACE")
    for number, p in enumerate(plugins):
        instances = 2 if number == 2 else 1
        allowed = {"Processor", "Automation", "AutomationList", "ConfiguredInput", "CustomSinks", "Channels",
                   "ConfiguredOutput", "PresetOutput", "ThruMap", "Channelmap", "lv2", "Port", "Controllable"}
        allowed.update(f"{direction}Map-{n}" for n in range(instances) for direction in ("Input", "Output"))
        require(all(e.tag in allowed for e in p.iter()) and len(p.findall("lv2")) == 1 and
                p.find("lv2").get("last-preset-uri") == "", "Unknown ACE state")
        require(p.get("count") == str(instances) and p.get("active") == "1" and
                p.get("custom") == p.get("user-latency") == p.get("use-user-latency") == "0" and
                p.find("ThruMap") is not None and not len(p.find("ThruMap")), "Unsupported ACE routing")
        for direction in ("Input", "Output"):
            for n in range(instances):
                node = p.find(f"{direction}Map-{n}")
                expected = [(str(i), str(i + n)) for i in range(2 // instances)]
                require(len(p.findall(f"{direction}Map-{n}")) == 1 and
                        [(c.get("from"), c.get("to")) for c in node] == expected and
                        all(c.tag == "Channelmap" and c.get("type") == "audio" for c in node), "Remapped ACE")
        ports = {c.get("symbol"): c.get("value") for c in p.findall("lv2/Port")}
        controls = {c.get("symbol"): c.get("value") for c in p.findall("Controllable")}
        require(ports == controls and
                len(ports) == len(p.findall("lv2/Port")) == len(p.findall("Controllable")) == (8, 3, 24)[number] and
                all(float("-inf") < float(x) < float("inf") for x in ports.values()), "Unverified ACE values")
        if number == 0:
            require(ports.get("sidech") == "0", "Active sidechain detector")
        if number == 1:
            require(ports.get("enable") == "1" and float(ports.get("blend", "0")) > 0, "Dry Reverb")
        if number == 2:
            require(ports.get("gl") == "8", "Missing live EQ boost")
        track.remove(p)
    # This native re-save creates two automatic whole-file regions in the source list.
    library = doc.find("Regions")
    require(library is not None and len(library) == 2 and
            all(r.tag == "Region" and r.get("automatic") == r.get("whole-file") == "1" for r in library),
            "Unexpected region library")
    library.clear()
    preflight({**files, XML: ET.tostring(doc)})


def fx_prepare(job, tail):
    job.unchanged()
    with tempfile.TemporaryDirectory(dir=job.tmp) as work:
        folder = Path(work)
        target = folder / "Fixture"
        clone(job.files, target)
        report, wav = job.worker(folder, "fx-save", 2, tail, -1)
        require(not wav and report == {"regions": "500"}, "Incomplete ACE save")
        files = fx_snapshot(target)
        require(files[XML + ".bak"] == job.files[XML] and
                all(files[f"{AUDIO}/{s}"] == job.files[f"{AUDIO}/{s}"] for s in TAKES), "Changed dry data")
        fx_validate(files, tail)
    job.unchanged()
    return files


def fx_run_copy(job, files, mode, count, tail, cancel=-1):
    """Only use generated fixtures or archive copies matched against this run's fixtures."""
    job.unchanged()
    split = mode in ("fx-split-playlist", "fx-split")
    baked = mode in ("fx-playlist", "fx-baked")
    expected = ("4", "1") if split else (("1", "1") if baked else ("500", "3"))
    with tempfile.TemporaryDirectory(dir=job.tmp) as work:
        folder = Path(work)
        target = folder / "Fixture"
        copy_tree(files, target)
        info, wav = job.worker(folder, mode, count, tail, cancel)
        check_tree(files, target)
        require((info["regions"], info["inserts"]) == expected,
                "Playlist or processors changed")
        pcm = wave_pcm(wav, END + tail, 2) if wav else None
        if pcm is not None:
            require(info["pcm"] == sha(pcm) and info["suffix_blocks"] == "0", "Worker PCM mismatch")
    job.unchanged()
    return info, pcm


def fx_mono(pcm, channel):
    """Ardour-compatible mono WAVE_FORMAT_EXTENSIBLE, Float32, unchanged sample bits."""
    samples = b"".join(pcm[i:i + 4] for i in range(4 * channel, len(pcm), 8))
    fmt = struct.pack("<HHIIHHHHI", 0xfffe, 1, 48000, 192000, 4, 32, 22, 32, 4)
    fmt += bytes.fromhex("0300000000001000800000aa00389b71")
    body = b"WAVEfmt " + struct.pack("<I", len(fmt)) + fmt
    body += b"fact" + struct.pack("<II", 4, len(samples) // 4) + b"data" + struct.pack("<I", len(samples)) + samples
    wav = b"RIFF" + struct.pack("<I", len(body)) + body
    require(wave_pcm(wav, len(pcm) // 8, 1) == samples, "Invalid prefix source")
    return wav


def fx_transform(files, pcm, tail):
    """Replace only the active playlist and remove only the first two ACE inserts."""
    require(len(pcm) == (END + tail) * 8, "Short prefix render")
    result = files.copy()
    doc = ET.fromstring(files[XML])
    track = doc.find(FX_TRACK)
    plugins = track.findall("Processor[@type='lv2']")
    require([p.get("unique-id") for p in plugins] == FX_URIS, "Wrong prefix")
    for p in plugins[:2]:
        track.remove(p)
    counter = int(doc.attrib["id-counter"])
    require(max(int(e.get("id")) for e in doc.iter() if e.get("id", "").isdigit()) <= counter < 2**63,
            "Unsafe source IDs")
    playlist = doc.find("Playlists/Playlist")
    attrs = dict(playlist.find("Region").attrib)
    for region in list(playlist):
        require(region.tag == "Region", "Unexpected playlist metadata")
        playlist.remove(region)
    sources = doc.find("Sources")
    for c, path in enumerate(FX_AUDIO):
        require(path not in result, "Source name already used")
        result[path] = fx_mono(pcm, c)
        counter += 1
        source = sources.find(f"Source[@name='{TAKES[c]}']")
        ET.SubElement(sources, "Source", dict(source.attrib, id=str(counter), name=Path(path).name))
        attrs[f"source-{c}"] = attrs[f"master-source-{c}"] = str(counter)
    # Fades and clip gains are already in the prefix PCM. One continuous
    # region preserves history across gaps and the requested tail.
    counter += 1
    attrs.update({"id": str(counter), "name": "D5 ACE prefix", "start": "a0",
                  "length": f"a{(END + tail) * TICKS}@a0", "scale-amplitude": "1",
                  "fade-in-active": "0", "fade-out-active": "0", "envelope-active": "0"})
    ET.SubElement(playlist, "Region", attrs)
    doc.set("id-counter", str(counter))
    result[XML] = ET.tostring(doc, encoding="utf-8", xml_declaration=True)
    return result


def fx_read(receipt, *, undo=False):
    """Check a receipt against the two saved trees. Disk data never returns to the worker."""
    match = re.fullmatch(r"([a-f0-9]{32})\.([a-f0-9]{64})", receipt)
    require(match, "Expected the exact effect-cache receipt")
    nonce, digest = match.groups()
    path = TEMP / ("d5-effects-" + nonce)
    with directory(path) as fd:
        info = os.fstat(fd)
        require(info.st_uid == os.geteuid() and stat.S_IMODE(info.st_mode) == 0o700, "Unsafe result directory")
        index = read_file(path / "index.json", 2048)
        require(sha(index) == digest, "Changed effect-cache index")
        meta = json.loads(index)
        require(isinstance(meta, dict) and meta.get("format") == "d5-ace-v1" and meta.get("prefix") == FX_PREFIX,
                "Wrong receipt type")
        original = fx_snapshot(path / "original/Fixture")
        require(seal(original) == meta["original_sha256"], "Stale original")
        fx_validate(original, meta["tail"])
        if not undo:
            cached = fx_snapshot(path / "cached/Fixture", baked=True)
            require(seal(cached) == meta["cached_sha256"], "Stale baked session")
    return original, meta


def fx_recover(receipt, undo):
    original, meta = fx_read(receipt, undo=undo)
    if not undo:
        return dict(status="intact", **meta)
    with fresh("d5-unbaked-") as root:
        target = root / "Fixture"
        copy_tree(original, target)
        require(fx_snapshot(target) == original, "Incomplete ACE restoration")
        return dict(status="restored", original_sha256=meta["original_sha256"], restored=str(target), byte_exact=True)


def fx_inspect(job, tail):
    files = fx_prepare(job, tail)
    refusals = {}
    for kind, reason in (("send", "Routing tap or latency"), ("sidechain", "Sidechain, bypass"),
                         ("detector", "Sidechain detector")):
        report, pcm = fx_run_copy(job, files, "fx-" + kind, 2, tail)
        require(pcm is None and report["refused"].startswith(reason), "Unverified routing refusal")
        refusals[kind] = report["refused"]
    return dict(status="ready", fixture="synthetic", backend="Dummy", rate=48000, regions=500,
                prefix=FX_PREFIX, live_suffix="eq", tail=tail, frames=END + tail, refused=refusals)


def fx_bake(job, tail, cancel=-1):
    blocks = (END + tail + 255) // 256
    require(1 <= tail <= 48000 and -1 <= cancel <= blocks * 4, "Invalid tail or cancellation")
    original = fx_prepare(job, tail)
    report, pcm = fx_run_copy(job, original, "fx-freeze", 2, tail, cancel)
    calls = int(report["freeze_calls"])
    if cancel >= 0:
        require(pcm is None and report["status"] == "cancelled" and calls >= cancel, "Unconfirmed cancellation")
        return dict(status="cancelled", freeze_calls=calls, result=None)
    require(report["status"] == "verified" and calls == blocks * 4 and report["hit_calls"] == "0" and
            report["key"] != report["stale_key"] and report["invalidation"] == "Stale->Empty",
            "Missing hit or invalidation after blend edit")
    _, prefix = fx_run_copy(job, original, "fx-reference", 2, tail)
    require(pcm == prefix, "D5 differs from native ACE prefix")
    nonzero = sum(left != 0 or right != 0 for left, right in struct.iter_unpack("<ff", pcm[END * 8:]))
    require(nonzero, "Expected a non-silent Reverb tail")
    _, before = fx_run_copy(job, original, "fx-reference", 3, tail)
    require(before != pcm and before is not None, "Inactive EQ suffix")
    cached = fx_transform(original, pcm, tail)
    _, replay = fx_run_copy(job, cached, "fx-playlist", 1, tail)
    require(replay == prefix, "Reopened prefix mismatch")
    _, after = fx_run_copy(job, cached, "fx-baked", 1, tail)
    require(after == before, "Live EQ output mismatch")
    errors = accuracy(after, before)
    with fresh("d5-effects-") as root:
        dry = root / "original/Fixture"
        baked = root / "cached/Fixture"
        for path, files in ((dry, original), (baked, cached)):
            path.parent.mkdir(mode=0o700)
            copy_tree(files, path)
        restored = fx_snapshot(dry)
        require(restored == original and fx_snapshot(baked, baked=True) == cached, "Session readback mismatch")
        # Reload only the exact, known session generated in this invocation.
        _, undo_pcm = fx_run_copy(job, restored, "fx-reference", 3, tail)
        require(undo_pcm == before, "Restored ACE chain changed")
        meta = dict(format="d5-ace-v1", prefix=FX_PREFIX, tail=tail, key=report["key"],
                    original_sha256=seal(original), cached_sha256=seal(cached),
                    prefix_pcm=sha(prefix), full_pcm=sha(before))
        index = (json.dumps(meta, sort_keys=True) + "\n").encode()
        receipt = root.name.removeprefix("d5-effects-") + "." + sha(index)
        result = dict(status="verified", fixture="synthetic", backend="Dummy", live_suffix="eq", rate=48000,
                      channels=2, frames=END + tail, tail_nonzero_frames=nonzero, regions_before=500, regions_after=1,
                      original=str(dry), cached=str(baked), receipt=receipt, after_pcm=sha(after),
                      restored_pcm=sha(undo_pcm), reopened_prefix_pcm=sha(replay), native_bit_exact=True,
                      freeze_calls=calls, hit_calls=0, invalidation=report["invalidation"],
                      stale_key=report["stale_key"], **errors, **meta)
        job.unchanged()
        write_new(root / "report.json", (json.dumps(result, sort_keys=True) + "\n").encode())
        write_new(root / "index.json", index)
        require(fx_read(receipt)[1] == meta, "Unverified published session")
        return result


def fx_parser(prog=None):
    parser = argparse.ArgumentParser(prog=prog, description="Reversible ACE prefix on synthetic sessions only.",
                                     allow_abbrev=False)
    actions = parser.add_subparsers(dest="action", required=True)
    scan = actions.add_parser("inspect", allow_abbrev=False, help="Check ACE, send and sidechain guards on Dummy")
    bake = actions.add_parser("bake", allow_abbrev=False, help="Retain original and baked copies after comparison")
    for action in (scan, bake):
        action.add_argument("--tail", type=int, required=True, help="Explicit tail cutoff in frames (1..48000)")
    bake.add_argument("--prefix", choices=[FX_PREFIX], required=True)
    bake.add_argument("--cancel-after", type=int, help="Stop after N prefix DSP calls")
    for name in ("verify", "undo"):
        action = actions.add_parser(name, allow_abbrev=False,
                                    help="Check saved data" if name == "verify" else "Copy back the original in /tmp")
        action.add_argument("--receipt", required=True)
    return parser, (scan, bake)


def fx_cli(args, make_job):
    try:
        if args.action in ("undo", "verify"):
            report = fx_recover(args.receipt, args.action == "undo")
        else:
            require(1 <= args.tail <= 48000, "Tail must be 1..48000")
            stop = getattr(args, "cancel_after", None)
            require(stop is None or 0 <= stop <= 4 * ((END + args.tail + 255) // 256), "Invalid cancellation")
            with tempfile.TemporaryDirectory(prefix="d5-freeze-", dir="/tmp") as work:
                job = make_job(Path(work))
                if args.action == "inspect":
                    report = fx_inspect(job, args.tail)
                else:
                    report = fx_bake(job, args.tail, -1 if stop is None else stop)
        print(json.dumps(report, sort_keys=True))
        return 130 if report["status"] == "cancelled" else 0
    except (OSError, ValueError, KeyError, TypeError, ET.ParseError, subprocess.SubprocessError) as error:
        print(f"Refused: {error}", file=sys.stderr)
        return 1

# END standalone effect-cache


def main(argv):
    parser, actions = fx_parser()
    for sub in actions:
        sub.add_argument("--build", type=Path, required=True, help="Trusted complete in-tree Linux Waf build")
    args = parser.parse_args(argv)
    return fx_cli(args, lambda work: freeze.Job(args.build, work))


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
