#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Compare live AudioRegion XML with ordinary, pending and capture saves.

Run python3 -B tools/lab/experiments/fade_roundtrip.py [--build-root CHECKOUT]
on Linux with bwrap, a configured Waf build, session_utils and its Studio prefix.
Only the observer is compiled. Every open uses a separate Dummy process with
private HOME and XDG directories. Use --keep-under DIR to retain the run.
With --reference PREVIOUS_RUN require identical live and reloaded region bytes
across two builds, including IDs. Session metadata such as timestamps may vary.
"""
import argparse
from pathlib import Path
import resource
import shutil
import sys
import tempfile
import xml.etree.ElementTree as ET

HERE = Path(__file__).resolve().parent
sys.dont_write_bytecode = True
sys.path.insert(0, str(HERE.parent / "perf"))
from record_guard import one, require
import strip_audio as lab

FADES = ("FadeIn", "InverseFadeIn", "FadeOut", "InverseFadeOut")


def signature(node):
    # Ignore libxml indentation, preserving every character inside events.
    text = node.text if node.tag == "events" else (node.text or "").strip()
    return node.tag, node.attrib, text, tuple(map(signature, node))


def compare(expected, actual, label):
    require(len(actual) == len(expected), f"{label} changed region count")
    for pos, (before, after) in enumerate(zip(expected, actual)):
        if signature(before) != signature(after):
            for name in FADES:
                a, b = before.find(name), after.find(name)
                if a is None and b is None:
                    continue
                require(a is not None and b is not None and signature(a) == signature(b),
                        f"{label} region {pos} altered {name}")
            raise ValueError(f"{label} region {pos} changed attributes, envelope or child order")


def snapshots(case, label, count):
    # Direct is built one live AudioRegion at a time outside the playlist's
    # cache scope. Its plain XML nodes also give a byte oracle for packed saves.
    direct = (case / f"{label}.xml").read_bytes()
    body = direct.split(b"<Direct>", 1)[1].split(b"</Direct>", 1)[0]
    clips = ET.fromstring(direct).findall("Region")
    require(len(clips) == count and len({c.attrib["id"] for c in clips}) == count, "Missing or duplicate live region")
    for kind in ("plain", "pending", "capture"):
        name = f"{label}.{kind}"
        raw = (case / name).read_bytes()
        root = ET.fromstring(raw)
        track = one(root, "Routes/Route[@name='Voice']")
        playlist = one(root, "Playlists/Playlist")
        require(root.get("version") == "7003" and track.get("audio-playlist") == playlist.attrib["id"],
                f"{name} lost active playlist")
        compare(clips, playlist.findall("Region"), name)
        if kind != "plain":
            require(raw.count(body) == 1, f"{name} changed packed region bytes")
    return clips


def curve(region, name="FadeIn"):
    return one(region, name + "/AutomationList")


def events(region, name="FadeIn"):
    return one(curve(region, name), "events").text


def validate(initial, fallback, edited):
    require(fallback[1].find("InverseFadeOut") is None, "Missing-inverse fixture inactive")
    for index, name in ((2, "FadeIn"), (3, "FadeOut")):
        wrapper = one(fallback[index], name)
        require(not len(wrapper) and wrapper.get("default") == "yes", f"Default {name} inactive")
    require(one(fallback[4], "Envelope").get("default") == "yes" and not len(curve(fallback[5], "Envelope")),
            "Missing default or empty envelope")
    ids = set()
    for before, after in zip(initial, edited):
        for name in FADES:
            old, new = curve(before, name), curve(after, name)
            expected = "fadein" if name.endswith("In") else "fadeout"
            require(old.attrib["id"] == new.attrib["id"] and new.attrib["id"] not in ids
                    and new.get("automation-id") == expected and new.get("time-domain") == "AudioTime"
                    and new.get("state") != "Write", f"Wrong curve identity {name}")
            ids.add(new.attrib["id"])
            require(events(before, name) == events(initial[0], name), "Initial fades must repeat")
    compare(initial[::12], edited[::12], "untouched neighbors")
    require(events(initial[1]) == events(edited[1]) and curve(edited[1]).get("interpolation-style") == "Linear"
            and curve(edited[1]).get("state") == "Play" and edited[1].get("fade-out-active") == "0"
            and curve(edited[1], "InverseFadeOut").get("state") == "Touch", "Metadata-only edit or Write conversion")
    for index in (2, 3):
        before = events(initial[index]).split()
        after = events(edited[index]).split()
        expected = before.copy()
        if index == 2:
            expected[3] = "0.0625"
        else:
            expected[2] = "a" + str(int(before[2][1:]) + 1)
        require(after == expected and before != after, "Single value or single superclock edit lost")
    for index in (4, 5, 11):
        require(all(events(initial[index], name) != events(edited[index], name) for name in FADES),
                f"Shape edit {index} did not replace all four curves")
    empty = curve(edited[6], "InverseFadeOut")
    require(empty.get("state") == "Off" and not len(empty), "Empty Write did not serialize as Off")
    for index, length in ((7, 64), (8, 65)):
        require(len(events(edited[index], "InverseFadeIn").splitlines()) == length, "Cache boundary missing")
    require(one(edited[9], "Extra/FadeProbe").get("note") == 'A & B <"tail">' and edited[9][0].tag == "Extra",
            "Lost extra node preceding Envelope")
    for index, value in ((5, .8125), (9, 0), (10, 1)):
        points = events(edited[index], "Envelope").split()
        require(len(points) >= 6 and float(points[3]) == value, f"Envelope edit {index} missing")


def run(work, root, reference):
    prefix = lab.build(root, work, HERE / "fade_roundtrip.cc")
    print("libardour SHA256", lab.digest(work / "libardour.so.3"), flush=True)
    if reference:
        print("Reference", reference, flush=True)
    for count in (127, 128, 1025):
        case = work / str(count)
        case.mkdir()
        (case / ".synthetic-fades").touch()
        lab.native_stage(work, prefix, case, "create")
        initial, fallback, edited = (snapshots(case, label, count) for label in ("initial", "fallback", "edited"))
        validate(initial, fallback, edited)
        digest = lab.digest(case / "Base/interchange/Base/audiofiles/synthetic.wav")
        for stage in ("standard", "capture", "recovery"):
            if stage == "recovery":
                # A stale Base.ardour makes recovery distinguishable from ordinary load.
                shutil.copyfile(case / "initial.capture", case / "Base/Base.ardour")
                shutil.copyfile(case / "edited.pending", case / "Base/Base.pending")
            lab.native_stage(work, prefix, case, stage)
            compare(edited, ET.parse(case / f"{stage}.xml").findall("Region"), stage)
            require(lab.digest(case / "Base/interchange/Base/audiofiles/synthetic.wav") == digest, "Changed source")
        if reference:
            for label in ("initial", "fallback", "edited", "standard", "capture", "recovery"):
                path = Path(case.name) / f"{label}.xml"
                require(lab.digest(work / path) == lab.digest(reference / path), f"Reference mismatch in {path}")
        print(f"PASS {count} regions, {4 * count} fades, 3 snapshots per writer and 3 reloads", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--build-root", type=Path, default=HERE.parents[2])
    parser.add_argument("--keep-under", type=Path)
    parser.add_argument("--reference", type=Path, help="directory printed after Fixtures in a successful prior run")
    args = parser.parse_args()
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    if args.keep_under:
        work = Path(tempfile.mkdtemp(prefix="fade-roundtrip-", dir=args.keep_under.resolve()))
        print("Fixtures", work, flush=True)
        run(work, args.build_root.resolve(), args.reference)
    else:
        with tempfile.TemporaryDirectory(prefix="fade-roundtrip-") as tmp:
            run(Path(tmp).resolve(), args.build_root.resolve(), args.reference)


if __name__ == "__main__":
    main()
