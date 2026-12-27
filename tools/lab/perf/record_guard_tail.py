#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Two stereo roles on Dummy. Verify first-cycle Stop, then ordinary fast Stop."""

import argparse
import hashlib
from pathlib import Path
import resource
import shutil
import tempfile
import xml.etree.ElementTree as ET

import record_guard as guard
from record_guard import one, require, sources, stamp
from record_guard_edges import BLOCKS, CUE, END, START, samples

ROLES = ("Voice", "Partner")
PLAIN = 42019
PLAIN_STOP = 50211
SUITES = {
    "quick": [("early", 256), ("last", 256), ("abort", 256)],
    "all": [("early", b) for b in BLOCKS] +
           [(mode, 256) for mode in ("last", "aligned", "before", "swap", "increase", "decrease", "repeat", "abort")],
}


def timing(mode, block):
    """Independent model in transport samples. Never infer the end from the file."""
    base = 73 + 3 * block // 4 + 16
    before = {"aligned": (0, 16), "swap": (17, -17), "increase": (0, -17)}.get(mode, (0, 17))
    after = {"increase": (0, 17), "decrease": (0, -17)}.get(mode, before)

    def cycle(sample):
        return CUE + (sample - CUE + block - 1) // block * block

    safe = cycle(END + base + max(before))
    target = cycle(END) if mode not in ("last", "aligned") else cycle(END + base)
    if mode == "before":
        target -= block
    abort = mode in ("abort", "cancel")
    config = (CUE, target, *before, *after, int(abort), int(mode == "repeat"), int(mode == "cancel"))
    return config, safe, tuple(base + x for x in before), tuple(base + x for x in after)


def durations(stop, initial, final, abort):
    lengths = {}
    for i, role in enumerate(ROLES):
        if not abort:
            lengths[START, role] = min(END, stop - initial[i]) - START
        lengths[PLAIN, role] = PLAIN_STOP - PLAIN - final[i]
    return lengths


def manifest(path, clips, punch=False):
    root = ET.parse(path).getroot()
    require(root.get("sample-rate") == "48000" and one(root, "TempoMap").get("superclocks-per-second") == "282240000",
            "wrong time base")
    for option in ("punch-in", "punch-out"):
        require(one(root, f"Config/Option[@name='{option}']").get("value") == str(int(punch)), "punch state")
    marker = one(root, "Locations/Location[@flags='IsAutoPunch']")
    require((marker.get("start"), marker.get("end")) == (stamp(START), stamp(END)), "punch moved")
    whole = root.findall("Regions/Region")
    media = root.findall("Sources/Source")
    require(len(root.findall("Playlists/Playlist")) == 2, "unexpected playlists")
    rows = {}
    seen = set()
    for role in ROLES:
        route = one(root, f"Routes/Route[@name='{role}']")
        playlist = one(root, f"Playlists/Playlist[@id='{route.attrib['audio-playlist']}']")
        require(playlist.get("orig-track-id") == route.attrib["id"], "wrong playlist")
        starts = sorted(start for start, r in clips if r == role and (not punch or start == START))
        require(len(playlist.findall("Region")) == len(starts), "extra or missing clip")
        for layer, start in enumerate(starts):
            length, rid, left, right = clips[start, role]
            region = one(playlist, f"Region[@layering-index='{layer}']")
            require(region.get("id") == rid, "changed clip")
            original, = [r for r in whole if sources(r) == (left, right)]
            for item, flag in ((region, "0"), (original, "1")):
                require(item.get("whole-file") == flag and item.get("channels") == "2" and
                        sources(item) == (left, right) == (item.get("master-source-0"), item.get("master-source-1")),
                        "source pair")
                require(item.get("start") == "a0" and item.get("length") == f"{stamp(length)}@{stamp(start)}",
                        "clip position or length")
                seen.add(item.attrib["id"])
            for side, sid in zip("LR", (left, right)):
                src = one(root, f"Sources/Source[@id='{sid}']")
                name = src.attrib["name"]
                require(Path(name).name == name and name.endswith(f"%{side}.wav") and src.find("xruns") is None,
                        "invalid channel or xrun")
                require(src.get("captured-for") == role and src.get("channel") == "0"
                        and src.get("natural-position") == stamp(start), "wrong role or source timestamp")
                seg = one(src, "SegmentDescriptors/SegmentDescriptor")
                require(seg.get("position") == "0" and seg.get("duration") == str(length)
                        and seg.get("time-domain") == "AudioTime", "wrong segment")
                rows[sid] = (name, length, route.get("id"), playlist.get("id"), original.get("id"))
                seen.add(sid)
    require(len(media) == len(rows) == 2 * len(whole) and len(seen) == 2 * len(rows),
            "aliased or orphaned media")
    return rows


def verify_files(case, rows, hashes, *, recovery=None):
    session = case / "Base"
    audio = session / "interchange/Base/audiofiles"
    require(not list(session.rglob("*.pending")) and not list((session / "dead").iterdir()), "unclean stop")
    paths = {audio / row[0] for row in rows.values()}
    recovery = recovery or {}
    for path, digest in recovery.items():
        require(path.parent == audio and path not in paths and not path.is_symlink()
                and hashlib.sha256(path.read_bytes()).digest() == digest, "changed recovery WAV")
    require(len(paths) == len(rows) and paths | set(recovery) == set(audio.iterdir()) == set(session.rglob("*.wav")),
            "WAV inventory")
    require(set(rows) == set(hashes), "unmatched SHA256")
    identities = {}
    for sid, (name, length, *_) in rows.items():
        path = audio / name
        require(path.is_file() and not path.is_symlink(), "invalid WAV")
        stat = path.stat()
        identities[sid] = (stat.st_dev, stat.st_ino)
        blob = path.read_bytes()
        samples(guard.wave_data(blob, length), (case / f"input-{sid}.f32").read_bytes(), path)
        require(hashlib.sha256(blob).hexdigest() == hashes[sid], f"changed file {name}")
    require(len(set(identities.values())) == len(rows), "aliased WAVs")
    return identities


def check_case(work, prefix, mode, block, expect_short):
    case = work / f"{mode}-{block}"
    case.mkdir()
    (case / ".record-guard-synthetic").touch()
    plan, safe, initial, final = timing(mode, block)
    (case / "tail.txt").write_text(" ".join(map(str, plan)))
    print(f"CASE {case.name}", flush=True)
    lines = guard.run_stage(work, prefix, case, block, 0)
    clips, hashes, stops = {}, {}, []
    for line in lines:
        if line.startswith("STOP "):
            stops.append(tuple(map(int, line.split()[1:])))
        elif line.startswith("ROLE "):
            _, start, role, latency, current, frames, copied, rid, left, right = line.split()
            index = ROLES.index(role)
            offset = initial[index] if int(start) == START else final[index]
            require(int(latency) == offset and int(current) == final[index] and frames == copied, line)
            key = int(start), role
            require(key not in clips, "duplicate clip")
            clips[key] = int(frames), rid, left, right
        elif line.startswith("MEDIA "):
            _, sid, sha = line.split()
            require(sid not in hashes and sid.isdigit(), "duplicate or invalid source")
            hashes[sid] = sha

    # Check every byte of the actual files even in a negative control.
    rows = manifest(case / "pair.xml", clips)
    first = manifest(case / "punch.xml", clips, punch=True)
    require(first == {sid: rows[sid] for (start, _), clip in clips.items() if start == START for sid in clip[2:]},
            "first take changed after second stop")
    require(rows == manifest(case / "Base/Base.ardour", clips), "save mismatch")
    identities = verify_files(case, rows, hashes)
    guard.run_stage(work, prefix, case, block, 1)
    require(rows == manifest(case / "reopened.xml", clips) == manifest(case / "Base/Base.ardour", clips),
            "reload mismatch")
    require(verify_files(case, rows, hashes) == identities, "media replaced on reload")

    target = plan[1]
    abort = mode in ("abort", "cancel")
    count = int(not abort)
    stop = target if abort or mode == "before" or expect_short else safe
    if mode == "cancel":
        stop += block
    expected = durations(stop, initial, final, abort)
    actual = {k: v[0] for k, v in clips.items()}
    require(actual == expected, f"wrong duration {actual}, expected {expected}")
    require(stops == [(START, target, stop, CUE if abort else stop, count, 1, 0, count),
                      (PLAIN, PLAIN_STOP, PLAIN_STOP, PLAIN_STOP, 1, 1, count, count + 1)], f"stop mismatch {stops}")
    losses = [END - START - actual[START, r] for r in ROLES] if not abort else []
    print(f"VERIFIED {case.name} request={target} stop={stop} loss={losses} plain={PLAIN_STOP} WAV={len(rows)}", flush=True)
    return len(rows)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--build-root", type=Path, default=guard.HERE.parents[2])
    parser.add_argument("--libardour", type=Path, help="copy an ABI-matched local engine into the sandbox")
    parser.add_argument("--keep-under", type=Path, help="retain the unique scratch directory here")
    parser.add_argument("--suite", choices=SUITES, default="all")
    parser.add_argument("--expect-short", action="store_true", help="negative control ONLY: require exact cfc4fce losses")
    args = parser.parse_args()
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    work = Path(tempfile.mkdtemp(prefix="record-tail-", dir=args.keep_under)).resolve()
    print(f"Scratch {work}", flush=True)
    prefix = guard.build(args.build_root.resolve(), work, tail=True)
    lib = work / "libardour.so.3"
    if args.libardour:
        shutil.copyfile(args.libardour.resolve(strict=True), lib)
    print("libardour SHA256", hashlib.sha256(lib.read_bytes()).hexdigest(), flush=True)
    failures = []
    count = 0
    cases = list(SUITES[args.suite])
    if args.suite == "all" and not args.expect_short:
        # Only the fixed engine has a second cycle in which to supersede
        # an already pending Stop with Abort.
        cases.append(("cancel", 256))
    for mode, block in cases:
        try:
            count += check_case(work, prefix, mode, block, args.expect_short)
        except (ValueError, RuntimeError) as exc:
            failures.append(f"{mode}-{block}")
            print(f"FAILED {mode}-{block} {exc}", flush=True)
    require(not failures, f"tail regression failed in {', '.join(failures)}")
    verdict = "OBSERVED cfc4fce truncation" if args.expect_short else "PASS full tails"
    print(f"{verdict}: {len(cases)} reloads, {count} WAV files", flush=True)
    if not args.keep_under:
        shutil.rmtree(work)


if __name__ == "__main__":
    main()
