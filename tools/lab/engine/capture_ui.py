# SPDX-License-Identifier: GPL-3.0-or-later
"""Synthetic GPUI recording driver for test_live_ui.py --capture-run.

Use the actual local keyboard for Stop and record. MCP is an observer here,
except for choosing the target, setting a punch and moving to the next start.
"""
import csv
from copy import deepcopy
import json
import math
import os
import runpy
import struct
from pathlib import Path
import subprocess as sp
import time
import xml.etree.ElementTree as ET


def prepare(root, mode, count, size, settle=0):
    path = root / "Studio/Studio.ardour"
    xml = ET.parse(path)
    xml.find("Config/Option[@name='default-time-domain']").set("value", "AudioTime")
    # Keep the original material in the visible 16 seconds. Extend the backing
    # track with short regions from a single existing synthetic source.
    audio = xml.findall("Playlists/Playlist/Region[@type='audio']")
    if mode == "series":
        playlist = xml.find("Playlists/Playlist[@name='Этюд.1']")
        source = playlist.find("Region")
        n = int(xml.getroot().get("id-counter"))
        assert len(audio) <= size <= 15000
        start = 48000 * 60
        for i in range(size - len(audio)):
            extra = deepcopy(source)
            n += 1
            extra.attrib.update({"id": str(n), "name": f"Archive.{i}",
                                 "length": f"a{4800 * 5880}@a{start * 5880}"})
            playlist.append(extra)
            start += 4800
        xml.getroot().set("id-counter", str(n + 1))
        xml.find("Locations/Location[@flags='IsSessionRange']").set("end", f"a{start * 5880}")
    xml.write(path, encoding="utf-8", xml_declaration=True)
    (root / "capture.json").write_text(json.dumps([mode, count, size, settle]))
    here = Path(__file__).resolve().parent
    sp.run(["g++", "-std=c++17", "-O2", here/"test_capture_ramp.cc", "-o", root/"ramp", "-ljack"], check=True)
    args = ["--ro-bind", here/"capture_ui.py", "/capture_ui.py",
            "--ro-bind", here.parent/"perf/record_guard.py", "/record_guard.py"]
    if mode.startswith("fail") or mode in ("gap", "loop-gap"):
        so = root / "fault.so"
        if mode in ("gap", "loop-gap"):
            (root / "omit-cycle").write_bytes(b"\0")
        source = "test_capture_cycle.cc" if mode in ("gap", "loop-gap") else "test_capture_failure.cc"
        sp.run(["g++", "-shared", "-fPIC", "-std=c++17", here / source, "-o", so, "-ldl",
                *(["-DPARTIAL_CAPTURE"] if mode == "fail-short" else []),
                *(["-Wl,--no-as-needed", "-ljack"] if mode in ("gap", "loop-gap") else [])], check=True)
        wrapper = root / "recorder"
        wrapper.write_text('#!/bin/sh\nexport LD_PRELOAD=/test/fault.so\nexec /app/host/dawlab-engine "$@"\n')
        wrapper.chmod(0o700)
        args += ["--ro-bind", wrapper, "/workspace/local/GPUI/host/dawlab-engine"]
    return args


def check_gap_edits(call, region, event):
    """An XRUN belongs to the source even when the playlist is edited."""
    rid, start, length = region["id"], region["start"], region["length"]
    assert start < event < start + length - 1
    def marks(i=rid):
        return call("clip.snapshot", region=i)["xrun_frames"]

    call("clip.move", region=rid, at=start + 24000)
    assert marks() == [event + 24000]
    call("edit.undo")
    assert marks() == [event]
    call("edit.redo")
    assert marks() == [event + 24000]
    call("edit.undo")
    call("clip.trim", region=rid, start=event + 1, end=start + length)
    assert marks() == []
    assert call("workspace.status")["xrun_regions"] == 0
    call("edit.undo")
    assert marks() == [event]

    # At a cut exactly on the marker it should occur on the right only.
    old = {r["id"] for r in call("session.regions")["value"] if r["id"] != rid}
    call("clip.split", region=rid, at=event)
    left, right = sorted((r for r in call("session.regions")["value"] if r["id"] not in old),
                         key=lambda r: r["start"])
    assert right["start"] == event and left["start"] + left["length"] == event
    assert marks(left["id"]) == [] and marks(right["id"]) == [event]
    call("edit.undo")
    assert marks() == [event]
    call("session.save")
    print("PASS GPUI XRUN move, trim, exact cut and undo/redo", event, flush=True)


def check_partial(journal):
    # The interrupted file must still be readable after the next take and close.
    body = journal.read_bytes()
    item = json.loads(body)
    wave = journal.parents[1] / item["path"]
    original = wave.read_bytes()
    data = runpy.run_path("/record_guard.py")["wave_data"](original, 4093)
    first = struct.unpack_from("<f", data)[0] * 262144
    assert first.is_integer() and 1 <= first <= 65521
    for i, (v,) in enumerate(struct.iter_unpack("<f", data)):
        assert v * 262144 == (int(first) - 1 + i) % 65521 + 1, i
    print("PASS GPUI partial flush preserves exactly 4093 frames across rearm and close", flush=True)
    dest = Path("rescue")
    dest.mkdir()
    sp.run(["/app/bin/daw-lab", "--recover-take", journal, "--out", dest], check=True, timeout=15)
    receipt, = dest.glob("recovered-*/report.json")
    row, = json.loads(receipt.read_text())["channels"]
    assert row["frames"] == 4093 and item["residual"] == 0
    recovered = (receipt.parent / row["output"]).read_bytes()
    assert struct.unpack_from("<Q", recovered, recovered.index(b"bext") + 346)[0] == item["start"]
    assert recovered[recovered.index(b"data") + 8:] == data
    assert original == wave.read_bytes() and body == journal.read_bytes()
    print("PASS partial BWF recovery with original position and identical PCM", flush=True)


def check_waves(saved, document, regions, omit=0):
    wave_data = runpy.run_path("/record_guard.py")["wave_data"]
    paths = set()
    bad = []
    marked = []
    for r in regions:
        assert r.get("channels") == "1" and r.get("start") == "a0"
        frames, remainder = divmod(int(r.get("length").split("@")[0][1:]), 5880)
        assert not remainder and frames >= 4096
        source = document.find(f"Sources/Source[@id='{r.get('source-0')}']")
        segment, = source.findall("SegmentDescriptors/SegmentDescriptor")
        assert int(segment.get("duration")) == frames and segment.get("position") == "0"
        path = saved.parent / "interchange/Studio/audiofiles" / source.get("name")
        assert path not in paths
        paths.add(path)
        data = wave_data(path.read_bytes(), frames)
        first = struct.unpack_from("<f", data)[0] * 262144
        assert first.is_integer() and 1 <= first <= 65521, (path.name, first)
        xruns = [int(x) for x in source.findtext("xruns", "").split()]
        if xruns:
            marked.append((path.name, xruns[:8]))
        # Keep examining the remaining takes after a broken WAV. Do not lose
        # the evidence for other sources, and never accept a real gap.
        jump = 0
        broken = []
        for i, (v,) in enumerate(struct.iter_unpack("<f", data)):
            expected = (int(first) - 1 + i + jump) % 65521 + 1
            if v * 262144 != expected:
                if len(broken) < 8:
                    broken.append((i, expected, v * 262144))
                jump += v * 262144 - expected
        if omit:
            assert len(broken) == 1 and jump % 65521 == omit, (path.name, broken)
            assert len(xruns) == 1, (path.name, xruns)
            print("JACK injected discontinuity at", broken[0][0], "source marker", xruns[0], flush=True)
        elif broken:
            bad.append((path.name, frames, broken, xruns[:8]))
    print("Source XRUN positions", marked, flush=True)
    assert not bad, ("discontinuous WAVs", len(bad), bad[:10])
    print("PASS JACK ramp with one known gap in" if omit else "PASS complete JACK ramp in",
          len(paths), "unique WAVs", flush=True)


def run(call, app, voice, send, close, tap):
    assert Path.cwd() == Path("/test") and not Path("/dev/snd").exists()
    assert os.environ["XDG_RUNTIME_DIR"] == "/test/runtime"
    mode, count, size, settle = json.loads(Path("capture.json").read_text())
    def read_tap():
        tap.stdin.write("\n")
        tap.stdin.flush()
        counters = list(map(int, tap.stdout.readline().split()))
        assert len(counters) == 3 and counters[0] > 0, counters
        return counters

    target = voice()["id"]
    call("workspace.select", route=target)
    call("workspace.record_target", route=target)
    origin = 120000
    call("transport.seek", frame=origin)
    now = time.monotonic_ns
    snapshots = []
    seen = set()

    def observe(recording, playing, minimum=0):
        deadline = time.monotonic() + 30
        while True:
            state = call("session.status")
            if state["recording"] == recording and state["playing"] == playing and state["frame"] >= minimum:
                return state
            if time.monotonic() > deadline:
                raise TimeoutError((mode, recording, playing, state))
            time.sleep(.025)

    def sync():
        state = observe(False, False)
        deadline = time.monotonic() + 15
        while True:
            ui = call("workspace.status")
            if ui["revision"] == state["revision"] and not ui["export_busy"]:
                return state
            if time.monotonic() > deadline:
                raise TimeoutError((ui["revision"], state["revision"]))
            time.sleep(.025)

    def arm():
        send(True)
        return observe(True, True)

    def stop():
        send(False)
        return sync()

    def files():
        return list(Path("exports").glob("dawlab-*/Studio/Studio.ardour"))

    print("GPUI capture", mode, "target", target, "workspaces", len(files()), flush=True)
    start_tap = read_tap()
    if mode in ("gap", "loop-gap"):
        import mmap
        looping = mode == "loop-gap"
        if looping:
            call("transport.set_loop", start=origin, end=origin + 72000)
        initial = sync()
        original = call("session.regions")["value"]
        with Path("omit-cycle").open("r+b") as signal, mmap.mmap(signal.fileno(), 1) as flag:
            if looping:
                send("loop")
                until = time.monotonic() + 8
                while time.monotonic() < until:
                    now_playing = observe(True, True)
                    if now_playing["analysis"]["pass"] == 2 and now_playing["frame"] >= origin + 12288:
                        break
                    time.sleep(.025)
                else:
                    raise TimeoutError("second pass of loop capture")
            else:
                arm()
                observe(True, True, origin + 6144)
            assert flag[0] == 0
            flag[0] = 1
            time.sleep(.2)
            assert flag[0] == 2, "JACK fixture did not omit a period"
        result = stop()
        rows = call("session.regions")["value"]
        new = [r for r in rows if r not in original]
        new.sort(key=lambda r: r["offset"])
        assert len(new) == 1 + looping and new[0]["offset"] == 0, new
        ui_marks = call("clip.snapshot", region=new[-1]["id"])["xrun_frames"]
        if looping:
            assert new[1]["offset"] == new[0]["length"] == 72000, new
            assert not call("clip.snapshot", region=new[0]["id"])["xrun_frames"]
            print("GPUI second pass", new[1]["offset"], "XRUN positions", ui_marks,
                  "take counter", result.get("last_capture_xruns"), flush=True)
        assert len(ui_marks) == 1, ui_marks
        for direction in (True, False):
            review = call("workspace.select_xrun", forward=direction)
            assert review["frame"] == ui_marks[0] and review["regions"] == [new[-1]["id"]], review
            status = call("workspace.status")
            assert status["selection"]["regions"] == review["regions"]
            assert status["xrun_regions"] == 1
            assert call("session.status")["frame"] == result["frame"]
        print("PASS next/previous capture mark selects the right lap without starting transport", flush=True)
        if not looping:
            check_gap_edits(call, new[0], ui_marks[0])
        print("Omitted one JACK cycle", result["block_size"], "xruns", result["xruns"],
              "take", result.get("last_capture_xruns"), flush=True)
    elif mode == "series":
        initial = sync()
        baseline = initial["xruns"]
        total = initial.get("capture_xruns_total")
        # A controlled idle interval separates time since launch from the
        # number of Stop/arm cycles. Never add waits to the measured loop.
        if settle:
            print("GPUI capture pre-arm idle seconds", settle, flush=True)
            time.sleep(settle)
        time.sleep(.15)
        arm()
        for i in range(count):
            time.sleep(.16)
            pressed = now()
            snap = stop()
            answer = now()
            assert snap["revision"] not in seen and not snap.get("failed_takes", 0), snap
            seen.add(snap["revision"])
            if snap.get("last_capture_xruns"):
                print("Capture XRUN during take", i + 1, snap["last_capture_xruns"], flush=True)
            # Same-position overdub. No seek/jump or wait inserted between
            # the editor acknowledgement and the next keyboard request.
            next_take = arm()
            ready = now()
            snapshots.append((i + 1, (answer - pressed) // 1000, (ready - pressed) // 1000,
                              next_take["xruns"] - baseline, snap["revision"]))
            if i % 10 == 0:
                print("GUI_TAKE", *snapshots[-1], flush=True)
        time.sleep(.16)
        last = stop()  # keep the extra readiness take and verify it, too
        if total is not None:
            print("GPUI capture XRUN", last["capture_xruns_total"] - total, flush=True)
        with Path("timings.csv").open("x") as stream:
            writer = csv.writer(stream)
            writer.writerow(("take", "editor_us", "next_us", "xruns", "revision"))
            writer.writerows(snapshots)
        for col in (1, 2):
            values = sorted(r[col] for r in snapshots)
            print("GPUI", col, "p50/p95/p99/max ms", *[values[math.ceil(q*count)-1]/1000 for q in (.5,.95,.99,1)])
        print("GPUI XRUN", snapshots[-1][3], "editor >1s", sum(r[1] > 1000000 for r in snapshots), flush=True)
    else:
        first = 125013
        end = first + 12503
        call("transport.set_punch", start=first, end=end)
        call("transport.punch", in_enabled=True, out_enabled=True)
        sync()
        baseline = call("session.status")["xruns"]
        original = call("session.regions")["value"]
        fail = mode.startswith("fail")
        jumping = mode.endswith("jump")
        play_jump = mode == "play-jump"
        cancel_jump = mode == "cancel-jump"
        if jumping:
            monitor = call("session.status")["auto_input"]
            call("transport.auto_play", enabled=play_jump)
            sheet = call("cue.list", first=0)
            assert sheet["items"][1]["locate"] == 156000, sheet
        for i in range(2):
            arm()
            observe(True, True, end)
            if mode == "fail-only" and i == 0:
                time.sleep(.15)
            if jumping and i == 0:
                # The navigation keystroke arrives before Stop can publish the new snapshot.
                send(False)
                send("next")
                if cancel_jump:
                    send("cancel")
                if play_jump:
                    state = observe(False, True, 156000)
                    assert state["selected_cue"] == 1 and state["auto_play"]
                else:
                    state = sync()
                    blocked = fail or cancel_jump
                    deadline = time.monotonic() + (1 if blocked else 5)
                    while state["frame"] != 156000 and time.monotonic() < deadline:
                        time.sleep(.05)
                        state = call("session.status")
                    assert not state["recording"] and not state["playing"]
                    assert (state["frame"] == 156000) != blocked, ("post-stop cue", mode, state["frame"])
                    assert (state["selected_cue"] == 1) != blocked
                assert state["auto_input"] == monitor
                print("PASS GPUI queued cue after Stop", mode, state["frame"], flush=True)
                if play_jump:
                    state = stop()
                    # A dropped Space used to leave the app rolling to session end.
                    assert state["stopped"] and state["frame"] < 156000 + 48000 * 2, (
                        "missed immediate Stop", state["stopped"], state["frame"])
                    print("PASS GPUI immediate stop after cue playback", state["frame"], flush=True)
                    call("transport.auto_play", enabled=False)
            else:
                state = stop()
            assert state.get("failed_takes", 0) == int(fail), state
            rows = call("session.regions")["value"]
            new = [r for r in rows if r not in original]
            assert len(new) == i + 1 - int(fail) and len(rows) == len(original) + len(new), new
            assert all((r["start"], r["length"], r["track"]) == (first, 12503, target) for r in new), new
            if not i:
                if fail:
                    journal, = Path("exports").glob("dawlab-*/Studio/failed-take-*/capture.json")
                    assert (journal.parents[1] / json.loads(journal.read_text())["path"]).is_file()
                call("transport.seek", frame=origin-4096)
                if mode == "seekroll":
                    send(False)
                    observe(False, True)
                    replay = stop()
                    assert replay["stopped"] and replay["frame"] < end + 48000 * 2, (
                        "missed immediate Stop after play", replay["stopped"], replay["frame"])
                    call("transport.seek", frame=origin-4096)
                sync()
        print("PASS GPUI", mode, "frame-accurate", [r["length"] for r in new], "XRUN", state["xruns"] - baseline, flush=True)
    blocks, gaps, overruns = [b-a for a,b in zip(start_tap, read_tap())]
    print("JACK input monitor blocks", blocks, "gaps", gaps, "XRUN", overruns, flush=True)
    assert blocks > 0
    close()
    assert app.wait(timeout=45) == 0
    saved, = files()
    if mode == "fail-short":
        check_partial(journal)
    assert not (saved.parent / ".dawlab-recording.json").exists()
    document = ET.parse(saved)
    captured = document.findall("Playlists/Playlist/Region[@type='audio']")
    if mode == "series":
        assert len(captured) == size + count + 1, len(captured)
        takes = document.findall("Playlists/Playlist[@name='Ника.1']/Region")
        assert len(takes) == 5 + count + 1 and len({r.get("id") for r in takes}) == len(takes)
        added = [r for r in takes if r.get("length", "").endswith(f"@a{origin * 5880}")]
        assert len(added) == count + 1, len(added)
        check_waves(saved, document, added)
    else:
        assert len(captured) == len(rows)
        added = [r for r in captured if r.get("id") in {row["id"] for row in new}]
        assert len(added) == len(new)
        if mode == "loop-gap":
            assert len({r.get("source-0") for r in added}) == 1
            added.sort(key=lambda r: int(r.get("start")[1:]))
            for r, entry in zip(added, new):
                assert int(r.get("start")[1:]) == entry["offset"] * 5880
                assert int(r.get("length").split("@")[0][1:]) == entry["length"] * 5880
            # Both passes are contiguous in a single WAV. Check it end-to-end.
            whole = deepcopy(added[0])
            whole.set("length", f"a{sum(r['length'] for r in new) * 5880}")
            check_waves(saved, document, [whole], result["block_size"])
        else:
            check_waves(saved, document, added, result["block_size"] if mode == "gap" else 0)
        if mode in ("gap", "loop-gap"):
            assert result.get("last_capture_xruns") == 1, "an omitted period must cause one warning"
            source = document.find(f"Sources/Source[@id='{added[0].get('source-0')}']")
            assert ui_marks == [new[-1]["start"] + int(source.findtext("xruns")) - new[-1]["offset"]], ui_marks
            print("PASS GPUI XRUN position matches saved source", ui_marks, flush=True)
            assert result["capture_xruns_total"] == initial["capture_xruns_total"] + 1
            assert gaps == 0, "source itself was not continuous"
    print("PASS GPUI saved copy", len(captured), flush=True)
