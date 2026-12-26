#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Dummy-only punch Stop + one-shot Locate. No installed engine is replaced.

From the repository root, with a matching Waf build and installation,
set D to an empty scratch directory outside the tree, CUES to the absolute
path to that build's libdaw_cues.a and TMPDIR to D. Run:

    p=tools/lab/perf
    python3 -B "$p/record_guard_locate.py" --pair "$D/ab" --cues-archive "$CUES"
    python3 -B "$p/record_guard_locate.py" --libardour "$D/ab/control/libardour.so.3" --quick --keep-under "$D"
    lib="$D/ab/candidate/libardour.so.3"
    python3 -B "$p/record_guard_locate.py" --libardour "$lib" --keep-under "$D"
    python3 -B "$p/record_guard_locate.py" --libardour "$lib" --keep-under "$D" --halt
    python3 -B "$p/record_guard_tail.py" --libardour "$lib" --keep-under "$D"

The unpatched control must reproduce the Locate failure (nonzero exit,
bad transition in DeclickToStop, final position 24557 instead of 7317).
The candidate uses record_guard_locate.patch alone, not stacked patches.
Both full suites require 14 reloads and 104 WAVs each. SaveSessionRequested
establishes signal order only. The fixture explicitly saves and reopens.
--halt additionally stops the Dummy engine during the wait, checks for a
single saved pair, restarts the backend and records an ordinary second take.
The pre-halt-fix patch (d6928a3) fails that check with Stop timeout.
The synthetic xrun tests cancellation, not recovery of missing hardware
input. This does not qualify GUI, external sync, loop, MIDI or RT deadlines.
"""
import argparse
import hashlib
from pathlib import Path
import resource
import shutil
import subprocess
import sys
import tempfile

import record_guard as guard
import record_guard_tail as tail
from record_guard import HERE, require

# Disjoint from the roll start (3821), punch, stop and ordinary next take.
FIRST, SECOND = 7317, 9091
CASES = [("pair", b) for b in tail.BLOCKS] + [
    (name, 256) for name in ("last", "aligned", "default", "late", "replace", "repeat", "cancel", "instant", "xrun")
]


def once(text, fragment, replacement):
    require(text.count(fragment) == 1, f"review changed fixture: {fragment[:60]}")
    return text.replace(fragment, replacement)


def build_pair(root, dest, archive):
    # Reuse the existing reproducible A/B builder with two more files.
    # Both the FSM constructor and its allocation site must be recompiled.
    src = (HERE / "record_guard_tail_build.py").read_text()
    src = once(src, '"session_transport.cc"]', '"session_transport.cc", "transport_fsm.cc"]')
    src = once(src, '"disk_writer.cc"]', '"disk_writer.cc", "ardour/transport_fsm.h"]')
    # Match libs/ardour/wscript's gettext domain. A mixed gettext domain
    # breaks the localized MusicalKey constructor during GUI startup.
    src = once(src, '-DPACKAGE="libardour9"', '-DPACKAGE="ardour9"')
    require(not dest.exists() and not dest.is_relative_to(root), "choose a fresh private build directory")
    with tempfile.TemporaryDirectory(prefix="locate-build-", dir=dest.parent) as tmp:
        tools = Path(tmp)
        builder = tools / "record_guard_tail_build.py"
        builder.write_text(src)
        shutil.copyfile(HERE / "record_guard.py", tools / "record_guard.py")
        shutil.copyfile(HERE / "record_guard_locate.patch", tools / "record_guard_tail.patch")
        subprocess.run([sys.executable, "-B", builder, "--build-root", root, "--output", dest,
                        "--cues-archive", archive], check=True)


def fixture(work):
    # Keep the native PCM observer, exact stop-cycle handshake and reload
    # checks in a single place. Extend only the command sequence and signals
    # of a scratch copy. Never edit the original fixture in the repository.
    src = (HERE / "record_guard_tail.h").read_text()
    src = once(src, "struct TailPass {", """struct TailPass {
    atomic<unsigned> first {0}, second {0}, early {0};
    bool injected = false;""")
    src = once(src, "auto p = make_shared<TailPass> ();", f"""auto p = make_shared<TailPass> ();
    string mode;
    ifstream scenario ("scenario.txt");
    check (!!(scenario >> mode), "Missing scenario");
    bool const halt = punch && mode == "halt";
    bool const late = punch && mode == "late";
    // A brand new SessionUtils profile has no saved transport masters.
    // Model a configured profile so restart does not create duplicate MIDI ports.
    if (halt && !Config->transport_master_state ()) {{
        Config->_transport_master_state = &TransportMasterManager::instance ().get_state ();
    }}
    bool const fault = punch && mode == "xrun";
    if (punch && mode == "default") check (!s.config.get_auto_play (), "Default Locate requires auto-play off");
    samplepos_t constexpr first = {FIRST}, second = {SECOND};""")
    src = once(src, "s.maybe_enable_record (false);", """s.Located.connect_same_thread (signals, [&s, p] {
        samplepos_t const pos = s.transport_sample ();
        if (pos == first || pos == second) {
            if (pos == first) ++p->first;
            else ++p->second;
            if (p->pass != 1 || p->save != 1) ++p->early;
        }
    });
    s.maybe_enable_record (false);""")
    src = once(src, "tracks, block, start, plan, punch]", "tracks, block, start, plan, punch, late, fault, halt]")
    src = once(src, "p->last = pos;", """p->last = pos;
        // A notification only, after the first drained block. No real device.
        if (fault && p->sent && !p->injected && pos == plan.target + block) {
            p->injected = true;
            s.xrun_recovery ();
        }""")
    src = once(src, "else if (plan.cancel && p->stop", "else if ((late || halt || plan.cancel) && p->stop")
    src = once(src, "s.request_stop (plan.abort && !plan.cancel, plan.repeat);", """s.request_stop (false, true);
    if (punch && !late) {
        if (mode == "default") s.request_locate (first);
        else s.request_locate (first, true, MustStop);
        if (mode == "replace") s.request_locate (second, true, MustStop);
        if (mode == "instant") s.request_stop (true, true);
    }""")
    src = once(src, "if (plan.cancel) {", "if (late || halt || plan.cancel) {")
    src = once(src, "\t\ts.request_stop (true, true);",
               """        if (halt) {
            check (!s.engine ().stop (), "Dummy stop failed");
            p->sent = 2;
            observe ("No save during Dummy stop", [&] { return p->pass && p->save; });
            check (!s.engine ().start (), "Dummy restart failed");
        } else if (late) s.request_locate (first, true, MustStop); else s.request_stop (true, true);""")
    src = once(src, 'observe ("Stop timeout", [&] { return p->ready || p->xruns; });',
               'observe ("Stop timeout", [&] { return p->ready || p->xruns > int (fault); });')
    src = once(src, 'check (!p->xruns && !s.capture_xruns (), "Xrun");',
               'check (p->injected == fault && p->xruns == int (fault) && !s.capture_xruns (), "Xrun");')
    src = once(src, 'signals.drop_connections ();', '''signals.drop_connections ();
    cout << "DEST " << start << ' ' << p->first << ' ' << p->second << ' '
         << p->early << ' ' << p->xruns << endl;''')
    for name in ("record_guard.cc", "record_guard_edges.h"):
        shutil.copyfile(HERE / name, work / name)
    cc = work / "record_guard.cc"
    cc.write_text('#include "ardour/transport_master_manager.h"\n' + cc.read_text())
    src = once(src, 'save (s, "punch");', """save (s, "punch");
    string next_mode;
    ifstream ("scenario.txt") >> next_mode;
    if (next_mode == "halt") {
        PBD::Mutex::Lock lock (s.engine ().process_lock ());
        for (unsigned r = 0; r < 2; ++r) {
            for (unsigned i = 0; i < 2; ++i) {
                ports[r][i] = s.engine ().current_backend ()->get_port_by_name (names[2 * r + i]);
                check (!!ports[r][i], "Missing restarted port");
            }
        }
        publish (s, ports, plan.after);
    }""")
    (work / "record_guard_tail.h").write_text(src)


def inspect(work, prefix, mode, block):
    case = work / f"{mode}-{block}"
    case.mkdir()
    (case / ".record-guard-synthetic").touch()
    plan, safe, initial, final = tail.timing("abort" if mode == "instant" else mode, block)
    (case / "tail.txt").write_text(" ".join(map(str, plan)))
    (case / "scenario.txt").write_text(mode)
    print("CASE", case.name, flush=True)
    lines = guard.run_stage(work, prefix, case, block, 0)
    clips, hashes, stops, dest = {}, {}, [], []
    for line in lines:
        if line.startswith(("STOP ", "DEST ")):
            (stops if line.startswith("STOP ") else dest).append(tuple(map(int, line.split()[1:])))
        elif line.startswith("ROLE "):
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

    abort, fault = mode in ("cancel", "instant"), mode == "xrun"
    complete = not (abort or fault or mode == "halt")
    count = int(not abort)
    received = safe if complete else plan[1] + (0 if mode == "instant" else block)
    target = (SECOND if mode == "replace" else FIRST) if complete else (tail.CUE if abort else received)
    require(dest == [(tail.START, int(target == FIRST), int(target == SECOND), 0, int(fault)),
                     (tail.PLAIN, 0, 0, 0, 0)], f"wrong count, order or stale destination: {dest}")
    require(stops == [(tail.START, plan[1], received, target, count, 1, 0, count),
                      (tail.PLAIN, tail.PLAIN_STOP, tail.PLAIN_STOP, tail.PLAIN_STOP, 1, 1, count, count + 1)],
            f"stop position, signal or history mismatch: {stops}")
    durations = tail.durations(received, initial, final, abort)
    require({k: v[0] for k, v in clips.items()} == durations, "capture range mismatch")
    if complete:
        require(all(clips[tail.START, role][0] == tail.END - tail.START for role in tail.ROLES),
                "short punch after queued locate")
    rows = tail.manifest(case / "pair.xml", clips)
    first = tail.manifest(case / "punch.xml", clips, punch=True)
    require(first == {sid: rows[sid] for (start, _), clip in clips.items() if start == tail.START
                      for sid in clip[2:]}, "first take changed")
    ids = tail.verify_files(case, rows, hashes)
    require(rows == tail.manifest(case / "Base/Base.ardour", clips), "save mismatch")
    guard.run_stage(work, prefix, case, block, 1)
    require(rows == tail.manifest(case / "reopened.xml", clips) == tail.manifest(case / "Base/Base.ardour", clips),
            "reload mismatch")
    require(tail.verify_files(case, rows, hashes) == ids, "media replaced on reload")
    lengths = [durations.get((tail.START, role), 0) for role in tail.ROLES]
    print(f"VERIFIED {case.name} stop={received} target={target} frames={lengths} undo={count} WAV={len(rows)}",
          flush=True)
    return len(rows)


def run(root, work, lib, quick, halt):
    temporary = work / "fixture"
    temporary.mkdir()
    fixture(temporary)
    # guard.build copies fixture sources from guard.HERE. The launcher
    # and backend isolation are exactly those of the ordinary tail suite.
    old, guard.HERE = guard.HERE, temporary
    try:
        prefix = guard.build(root, work, tail=True)
    finally:
        guard.HERE = old
    shutil.copyfile(lib, work / "libardour.so.3")
    print("libardour SHA256", hashlib.sha256((work / "libardour.so.3").read_bytes()).hexdigest(), flush=True)
    cases = [("halt", 256)] if halt else [("pair", 256)] if quick else CASES
    total = sum(inspect(work, prefix, mode, block) for mode, block in cases)
    print(f"PASS paired Stop and Locate: {len(cases)} reloads, {total} WAV files")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    cli.add_argument("--build-root", type=Path, default=HERE.parents[2])
    op = cli.add_mutually_exclusive_group(required=True)
    op.add_argument("--pair", type=Path, help="build both engines in this new path only")
    op.add_argument("--libardour", type=Path, help="run tests with this private libardour.so.3")
    cli.add_argument("--cues-archive", type=Path)
    cli.add_argument("--keep-under", type=Path)
    modes = cli.add_mutually_exclusive_group()
    modes.add_argument("--halt", action="store_true", help="stop and restart the Dummy backend during the drain")
    modes.add_argument("--quick", action="store_true", help="only Stop + one MustStop at 256 frames")
    args = cli.parse_args()
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    tree = args.build_root.resolve(strict=True)
    if args.pair:
        require(args.cues_archive and not args.keep_under and not args.quick and not args.halt, "use --pair and --cues-archive")
        build_pair(tree, args.pair.resolve(), args.cues_archive.resolve(strict=True))
    else:
        require(args.keep_under and not args.cues_archive, "use --libardour and --keep-under")
        parent = args.keep_under.resolve(strict=True)
        require(not parent.is_relative_to(tree), "choose a separate scratch directory")
        folder = Path(tempfile.mkdtemp(prefix="punch-locate-", dir=parent))
        print("Scratch", folder, flush=True)
        run(tree, folder, args.libardour.resolve(strict=True), args.quick, args.halt)
