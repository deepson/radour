#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Check the running engine against an isolated two-track Stop/Locate and disk failure fixture."""
import argparse
import hashlib
import importlib.util
import re
from pathlib import Path
import resource
import shutil
import tempfile

import record_guard as guard
import record_guard_tail as tail
from record_guard import require

HERE = Path(__file__).resolve().parent
ORIGINAL = ("pair", "instant", "cancel", "xrun", "halt")
SAFE = ORIGINAL + ("slow", "slow-abort", "redirect", "serial")
BURSTS = ("rearm", "seekroll")
PLAYBACK = ("autoplay", "play")
FAULTS = ("fail", "fail-only")
SUITES = {"safe": SAFE, "burst": BURSTS + PLAYBACK, "fault": FAULTS, "baseline": ("fail-only",),
          "all": SAFE + BURSTS + PLAYBACK + FAULTS}


def fixture(root, work):
    path = root / "tools/lab/perf/record_guard_locate.py"
    require(hashlib.sha256(path.read_bytes()).hexdigest() ==
            "08183b53c1f8474c49291145e8a719718b0837705184fbc563c44d418a42b808", "need locate.py from 78570f5")
    require(hashlib.sha256(path.with_suffix(".patch").read_bytes()).hexdigest() ==
            "1fbde8b089d4820692845c6632faf9843a8bdfd3c110bb07c4caffbbb29bb50c", "need locate.patch from 78570f5")
    spec = importlib.util.spec_from_file_location("locate", path)
    loc = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(loc)
    once = loc.once
    loc.fixture(work)
    cc = work / "record_guard.cc"
    cc.write_text(once(cc.read_text(), "using namespace ARDOUR;",
                       (HERE / "record_guard_locate_stress.h").read_text() + "\nusing namespace ARDOUR;"))
    header = work / "record_guard_tail.h"
    src = once(header.read_text(), "bool injected = false;", """bool injected = false;
    atomic<bool> restarted {false}, parked {false};
    bool armed = false;
    samplepos_t restart = -1;""")
    src = once(src, 'bool const halt = punch', '''bool const burst = punch && (mode == "seekroll" || mode == "rearm" || mode == "autoplay" || mode == "play");
    bool const serial = punch && mode == "serial";
    bool const delayed = punch && (mode == "slow" || mode == "slow-abort" || mode == "redirect");
    bool const failed = punch && (mode == "fail" || mode == "fail-only");
    check (ProbeDisk::real_write != nullptr, "Missing libsndfile");
    if (delayed || failed) {
        ProbeDisk::session = &s;
        ProbeDisk::state = failed ? ProbeDisk::Fail : ProbeDisk::Delay;
    }
    bool const halt = punch''')
    src = once(src, "late, fault, halt]", "late, fault, halt, burst, serial]")
    src = once(src, "if (p->sent && quiet (s))", """if (ProbeDisk::state == ProbeDisk::Inside) {
            ++ProbeDisk::cycles;
        }
        if (serial && p->sent && !p->restarted && quiet (s)) {
            p->parked = true;
            return;
        }
        if ((burst || serial) && p->sent && p->save && s.transport_state_rolling ()) {
            if (!p->restarted) {
                p->restart = s.transport_sample ();
                p->armed = s.get_record_enabled ();
                p->restarted = true;
            }
            return;
        }
        if (p->sent && quiet (s))""")
    src = once(src, "if (punch && !late)", 'if (punch && !late && mode != "fail-only")')
    src = once(src, 'if (mode == "instant")', '''if (burst) {
            // Explicit API commands in one dispatch window, not GTK gestures.
            check (s.get_record_enabled (), "Expected Enabled after punch-out");
            if (mode == "seekroll" || mode == "rearm") {
                s.maybe_enable_record ();
                check (s.get_record_enabled (), "Rearm request rejected");
            }
            if (mode == "rearm" || mode == "play") s.request_roll ();
            else s.request_locate (second, true, MustRoll);
        }
        if (mode == "instant")''')
    src = once(src, "p->sent = 1;", """p->sent = 1;
    if (delayed) {
        observe ("No input flush", [&] { return ProbeDisk::state != ProbeDisk::Delay || p->ready; });
        if (mode == "redirect") s.request_locate (second, true, MustStop);
        if (mode == "slow-abort") s.request_stop (true, true);
        observe ("No cycles during flush", [&] {
            return ProbeDisk::cycles >= 4 || ProbeDisk::state != ProbeDisk::Inside;
        });
        bool const held = ProbeDisk::state == ProbeDisk::Inside && ProbeDisk::cycles >= 4 &&
                          !p->pass && !p->save && !p->first && !p->second;
        if (ProbeDisk::state == ProbeDisk::Inside) ProbeDisk::state = ProbeDisk::Release;
        check (held, "Premature transition or missing delayed flush");
    }
    if (serial) {
        observe ("No stable destination", [&] { return p->parked.load (); });
        check (p->first == 1 && p->pass == 1 && p->save == 1 && s.transport_sample () == first, "Early rearm");
        s.maybe_enable_record ();
        s.request_roll ();
    }
    if (burst || serial) {
        observe ("Restart timeout", [&] { return p->restarted || p->ready; });
        if (p->restarted) s.request_stop (false, true);
    }""")
    src = once(src, "signals.drop_connections ();", """signals.drop_connections ();
    if (punch) {
        cout << "PROBE " << mode << ' ' << ProbeDisk::state << ' ' << ProbeDisk::cycles
             << ' ' << p->restart << ' ' << p->armed << endl;
        if (delayed || failed) check (ProbeDisk::state == ProbeDisk::Done, "No synthetic flush");
    }""")
    # A rejected track must not occupy a layer. The healthy partner still
    # owns the first history entry. Verify both together on the next take.
    # For injected faults Python verifies the exact signal count for both the
    # legacy failure (1) and the successful recovery (0) after reading the log.
    src = once(src, 'check (p->pass == !plan.abort', 'check ((failed ? p->pass <= 1 : p->pass == !plan.abort)')
    src = once(src, 'check (clips.size () == s.undo_depth ()', """if (failed && !p->pass && r == 0) {
            check (clips.empty () && p->copied[0] == 12503, "Partial channel attached");
            ofstream ref ("surviving.f32", ios::binary);
            ref.write (reinterpret_cast<const char*> (p->reference[0][1].data ()), p->copied[0] * sizeof (Sample));
            check (!!ref, "Writing recovery reference");
            continue;
        }
        bool const prior_failed = !punch && !r && (mode == "fail" || mode == "fail-only");
        check (clips.size () + prior_failed == s.undo_depth ()""")
    src = once(src, 'clips.at (depth)', 'clips.at (depth - prior_failed)')
    src = once(src, 'if (stage) {', """if (stage) {
        string scenario;
        ifstream ("scenario.txt") >> scenario;
        bool const partial = scenario == "fail" || scenario == "fail-only";""")
    src = once(src, 'check (full[r].size () == count', """unsigned const layers = n - (n && !r && partial);
                check (full[r].size () == count - (!r && partial)""")
    src = once(src, 'full[r].lower_bound (n)', 'full[r].lower_bound (layers)')
    header.write_text(src)
    return loc


def build(root, work, lib):
    folder = work / "fixture"
    folder.mkdir()
    loc = fixture(root, folder)
    old, guard.HERE = guard.HERE, folder
    try:
        prefix = guard.build(root, work, tail=True)
    finally:
        guard.HERE = old
    shutil.copyfile(lib, work / "libardour.so.3")
    return loc, prefix


def values(lines, prefix):
    return [tuple(map(int, line[len(prefix):].split())) for line in lines if line.startswith(prefix)]


def check_flush_failure(case, mode, exc):
    """Recognize only this injected failure. Never treat a generic crash as its reproduction."""
    require("stage=0 exit=1 log=" in str(exc), f"unexpected native failure {exc}")
    lines = (case / "profile-0/log.txt").read_text().splitlines()
    errors = [s for s in lines if "[ERROR]" in s]
    require(any("cannot write to disk" in s for s in errors) and
            any('"recorder:Voice": cannot flush captured data to disk!' in s for s in errors) and
            all("cannot write to disk" in s or "cannot flush captured data" in s or "Voice-1%R.wav" in s
                for s in errors), f"unexpected errors {errors}")
    require("Record guard: Source mismatch" in lines and not any("[FATAL]" in s for s in lines), "failure type")
    require(values(lines, f"PROBE {mode} ") == [(5, 0, -1, 0)], "write fault not injected")
    locate = mode == "fail"
    require(values(lines, "DEST ") == [(12013, int(locate), 0, 0, 0)], "unexpected failure destination")
    require(values(lines, "STOP ") == [(12013, 24557 if locate else 25069, 25069,
                                      7317 if locate else 25069, 1, 1, 0, 1)], "failure signal order")
    audio = case / "Base/interchange/Base/audiofiles"
    require({p.name for p in audio.iterdir()} == {"Voice-1%L.wav", "Partner-1%L.wav", "Partner-1%R.wav"},
            "unexpected failed capture inventory")
    for p in audio.iterdir():
        require(p.is_file() and not p.is_symlink(), "invalid WAV")
        guard.wave_data(p.read_bytes(), 0 if p.name.startswith("Voice") else 12503)
    return "failed flush still emitted pass/save and committed history, Voice L=0 R=absent"


def verified_fault(case, mode, exc):
    """The native guard checks for zero errors by default. Accept only the injected pair."""
    if "stage=0 exit=0 log=" not in str(exc):
        return None
    lines = (case / "profile-0/log.txt").read_text().splitlines()
    errors = [s.split("[ERROR]: ")[-1] for s in lines if "[ERROR]" in s]
    require(lines.count("PASS 0") == 1 and not any("[FATAL]" in s for s in lines)
            and len(errors) == 2 and re.fullmatch(r"AudioDiskstream [0-9]+: cannot write to disk", errors[0])
            and errors[1] == 'AudioDiskstream "recorder:Voice": cannot flush captured data to disk!',
            f"unexpected fault log {errors}")
    require(values(lines, f"PROBE {mode} ") == [(5, 0, -1, 0)], "write fault not injected")
    require(values(lines, "DEST ") == [(12013, 0, 0, 0, 0), (42019, 0, 0, 0, 0)], "stale seek")
    target = 24557 if mode == "fail" else 25069
    require(values(lines, "STOP ") == [(12013, target, 25069, 25069, 0, 1, 0, 1),
                                       (42019, 50211, 50211, 50211, 1, 1, 1, 2)], "false completion")
    return lines


def verify_capture(case, lines, initial, final, recovery):
    # Compare the real clips and files even in a failing transport case.
    clips, hashes = {}, {}
    for line in lines:
        if line.startswith("ROLE "):
            _, start, role, lat, current, n, copied, rid, left, right = line.split()
            index = tail.ROLES.index(role)
            key = int(start), role
            require(key not in clips and n == copied and int(lat) == initial[index]
                    and int(current) == final[index], line)
            clips[key] = int(n), rid, left, right
        elif line.startswith("MEDIA "):
            _, sid, sha = line.split()
            require(sid.isdigit() and sid not in hashes, "duplicate source")
            hashes[sid] = sha
    rows = tail.manifest(case / "pair.xml", clips)
    first = tail.manifest(case / "punch.xml", clips, punch=True)
    require(first == {sid: rows[sid] for (start, _), clip in clips.items() if start == tail.START
                      for sid in clip[2:]}, "first take changed")
    ids = tail.verify_files(case, rows, hashes, recovery=recovery)
    require(rows == tail.manifest(case / "Base/Base.ardour", clips), "save mismatch")
    return clips, hashes, rows, ids


def outcome(mode, lines, lengths, initial, final):
    probe, = values(lines, f"PROBE {mode} ")
    state, cycles, restart, armed = probe
    delayed = mode in ("slow", "slow-abort", "redirect")
    require((state == 5 and cycles >= 4) if delayed else (state == cycles == 0), "flush gate")
    stops = values(lines, "STOP ")
    dest = values(lines, "DEST ")
    require(len(stops) == len(dest) == 2 and stops[1] == (42019, 50211, 50211, 50211, 1, 1, 1, 2)
            and dest[1] == (42019, 0, 0, 0, 0), "ordinary take or stale destination")
    actual = stops[0][2]
    require(lengths == tail.durations(actual, initial, final, False), f"WAV boundary {lengths}")
    collision = mode in ("rearm", "seekroll")
    if collision and actual == 24557:
        target = 24557 if mode == "rearm" else 9091
        require((restart, armed) == (target, 0) and dest[0] == (12013, 0, 2 * int(mode == "seekroll"), 0, 0)
                and stops[0] == (12013, 24557, 24557, target, 1, 1, 0, 1), f"changed collision {probe} {dest} {stops}")
        return "short punch, losses 240/257 and record disabled on restart"
    target = {"slow-abort": 25069, "redirect": 9091, "seekroll": 9091, "autoplay": 9091}.get(mode, 7317)
    roll = mode == "serial" or collision or mode in PLAYBACK
    require((restart, armed) == ((target, int(mode not in PLAYBACK)) if roll else (-1, 0)), f"restart {probe}")
    require(stops[0] == (12013, 24557, 25069, target, 1, 1, 0, 1), f"stop {stops}")
    # A new Stop at the same sample can emit Located again. The native
    # serial checkpoint checks the first arrival before requesting Roll.
    require(dest[0] == (12013, int(target == 7317) * (1 + roll), int(target == 9091) * (1 + roll), 0, 0),
            f"unexpected destination {dest}")
    return None


def trial(work, prefix, mode):
    case = work / mode
    case.mkdir()
    (case / ".record-guard-synthetic").touch()
    plan, safe, initial, final = tail.timing("early", 256)
    if mode == "fail-only":
        plan = (plan[0], safe, *plan[2:])
    (case / "tail.txt").write_text(" ".join(map(str, plan)))
    (case / "scenario.txt").write_text(mode)
    print("CASE", mode, flush=True)
    try:
        lines = guard.run_stage(work, prefix, case, 256, 0)
    except RuntimeError as exc:
        if mode not in FAULTS:
            raise
        lines = verified_fault(case, mode, exc)
        if lines is None:
            return check_flush_failure(case, mode, exc)
    else:
        require(mode not in FAULTS, "write failure was not surfaced")
    recovery = {}
    if mode in FAULTS:
        audio = case / "Base/interchange/Base/audiofiles"
        for side, frames in (("L", 0), ("R", 12503)):
            path = audio / f"Voice-1%{side}.wav"
            require(path.is_file() and not path.is_symlink(), "recovery file missing")
            data = guard.wave_data(path.read_bytes(), frames)
            if frames:
                tail.samples(data, (case / "surviving.f32").read_bytes(), path)
            recovery[path] = hashlib.sha256(path.read_bytes()).digest()
    clips, hashes, rows, ids = verify_capture(case, lines, initial, final, recovery)
    guard.run_stage(work, prefix, case, 256, 1)
    require(rows == tail.manifest(case / "reopened.xml", clips) == tail.manifest(case / "Base/Base.ardour", clips),
            "reload mismatch")
    require(tail.verify_files(case, rows, hashes, recovery=recovery) == ids, "media replaced on reload")
    if mode in FAULTS:
        expected = tail.durations(25069, initial, final, False)
        del expected[tail.START, "Voice"]
        require({k: v[0] for k, v in clips.items()} == expected, "damaged healthy track or next take")
        print(f"CHECKED {mode} partial write, recovery PCM, history, reload, next take", flush=True)
        return None
    result = outcome(mode, lines, {k: v[0] for k, v in clips.items()}, initial, final)
    print(f"CHECKED {mode} PCM, history, reload, {len(rows)} WAV", flush=True)
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--build-root", type=Path, default=HERE.parents[2])
    parser.add_argument("--libardour", type=Path, required=True)
    parser.add_argument("--keep-under", type=Path, required=True)
    parser.add_argument("--suite", choices=SUITES, default="all")
    parser.add_argument("--expect-defects", action="store_true", help="require the exact known failures of 78570f5")
    args = parser.parse_args()
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    root = args.build_root.resolve(strict=True)
    parent = args.keep_under.resolve(strict=True)
    require(not parent.is_relative_to(root), "use a dedicated temporary directory")
    work = Path(tempfile.mkdtemp(prefix="locate-stress-", dir=parent))
    print("Scratch", work, flush=True)
    loc, prefix = build(root, work, args.libardour.resolve(strict=True))
    print("libardour SHA256", hashlib.sha256((work / "libardour.so.3").read_bytes()).hexdigest(), flush=True)
    failures = []
    for mode in SUITES[args.suite]:
        if args.expect_defects and mode in PLAYBACK:
            continue  # These controls were not in the original characterization.
        try:
            if mode in ORIGINAL:
                loc.inspect(work, prefix, mode, 256)
                continue
            symptom = trial(work, prefix, mode)
            expected = args.expect_defects and mode in BURSTS + FAULTS
            require(bool(symptom) == expected, symptom or f"expected defect missing in {mode}")
            print(f"OBSERVED {mode} {symptom}" if symptom else f"VERIFIED {mode}", flush=True)
        except (ValueError, RuntimeError) as exc:
            print("FAILED", mode, exc, flush=True)
            failures.append(mode)
    require(not failures, f"failed cases {failures}")
    print("Characterization complete" if args.expect_defects else "PASS", args.suite)


if __name__ == "__main__":
    main()
