# SPDX-License-Identifier: GPL-3.0-or-later
"""Private live-host tests. Run using test_live.py --commit, never on a user JACK graph."""
import csv
import json
import math
import os
import shutil
import subprocess as sp
import xml.etree.ElementTree as ET
from pathlib import Path
import time

START = 12013
END = START + 12503


def wait_out(call):
    deadline = time.monotonic() + 4
    while time.monotonic() < deadline:
        status = call("transport.status")
        assert status["rolling"] and status["record_enabled"], status
        if status["sample"] >= END:
            return
        time.sleep(.002)
    raise TimeoutError("transport did not reach punch-out")


def record(call, folder, mode, port):
    old = call("session.regions")
    call("music.edit", {"op": "transport.set_punch", "start": START, "end": END})
    call("music.edit", {"op": "transport.punch", "in_enabled": True, "out_enabled": True})
    call("transport.seek", START - 4096)
    call("take.start", port, 0)
    wait_out(call)
    if mode == "fail-only":
        time.sleep(.15)
    failure = mode.startswith("fail")
    call("take.finish", error="capture_write_failed" if failure else None)
    if failure:
        assert old == call("session.regions"), "partial take on playlist"
        archive, = folder.glob("failed-take-*/capture.json")
        source = json.loads(archive.read_text())["path"]
        assert (folder / source).is_file()
        assert not (folder / ".dawlab-recording.json").exists()
    status = call("transport.status")
    assert status["stopped"] and not status["record_enabled"] and status["sample"] >= END
    call("transport.seek", START - 6144)
    if mode == "seekroll":
        call("transport.play")
        status = call("transport.status")
        assert status["rolling"] and not status["record_enabled"]
        call("transport.stop")
        call("transport.seek", START - 6144)
    call("take.start", port, 0)
    wait_out(call)
    result = call("take.finish")["transport"]
    assert result["stopped"] and not result["record_enabled"] and not result["capture_xruns"]
    rows = call("session.regions")
    fresh = [r for r in rows if r not in old]
    assert len(rows) == len(old) + len(fresh) and len(fresh) == (1 if failure else 2), fresh
    assert all((r["start"], r["offset"], r["length"]) == (START, 0, END - START) for r in fresh), fresh
    assert not (folder / ".dawlab-recording.json").exists()
    print("PASS JACK", mode, "frames", [r["length"] for r in fresh], "xruns", result["xruns"], flush=True)
    return rows


def series(call, port, count, regions):
    """Time the real host replies, including a complete region-list refresh and re-arm.
    The client is a protocol driver, so these numbers exclude GPUI paint latency.
    """
    now = time.monotonic_ns
    data = []
    before = call("session.regions")
    assert len(before) == regions
    first_xruns = call("transport.status")["xruns"]
    target = port
    pos = START
    call("transport.seek", pos)
    assert call("take.start", target, 0)["transport"]["recording"]
    for i in range(count):
        time.sleep(.15)
        assert call("transport.status")["recording"]
        stop = now()
        result = call("take.finish")["transport"]
        reply = now()
        assert result["stopped"] and not result["record_enabled"]
        rows = call("session.regions")
        read = now()
        assert len(rows) == regions + i + 1
        if not i:
            identifiers = {r["id"] for r in before}
            row, = [r for r in rows if r["id"] not in identifiers]
            target = {"track": row["track_id"], "input": port}
        newest = [r for r in rows if r["track_id"] == target["track"]]
        assert len(newest) == i + 1 and any(r["start"] == pos and r["length"] >= 4096 for r in newest)
        pos += 113
        call("transport.seek", pos)
        assert call("take.start", target, 0)["transport"]["recording"]
        ready = now()
        data.append([i + 1, (reply-stop)//1000, (read-stop)//1000, (ready-stop)//1000,
                     result["capture_xruns"], result["xruns"]-first_xruns])
        if i % 10 == 0:
            print("TAKE", *data[-1], flush=True)
    # This additional arm measures readiness after the last Stop. Do not retain it.
    call("take.abort")
    assert by_id(rows) == by_id(call("session.regions"))
    fields = ("take", "finish_us", "read_us", "next_us", "capture_xruns", "total_xruns")
    with Path("/test/timings.csv").open("x") as stream:
        writer = csv.writer(stream)
        writer.writerow(fields)
        writer.writerows(data)
    for idx in (1, 2, 3):
        values = sorted(r[idx] for r in data)
        print(fields[idx], "p50/p95/p99/max ms", *[values[math.ceil(q*len(data))-1]/1000 for q in (.5,.95,.99,1)])
    print("capture XRUN", sum(r[4] for r in data), "total XRUN", data[-1][5],
          "ready >1s", sum(r[3] > 1000000 for r in data), flush=True)
    return rows


def by_id(rows):
    return sorted(rows, key=lambda row: row["id"])


def connections():
    graph = {}
    for line in sp.check_output(["jack_lsp", "-c"], text=True, timeout=5).splitlines():
        if line[:1].isspace():
            links.add(line.strip())
        else:
            links = graph[line] = set()
    return graph


def await_links(port, wanted):
    deadline = time.monotonic() + 4
    while True:
        actual = connections().get(port)
        if actual == wanted:
            return
        assert time.monotonic() < deadline, (port, wanted, actual)
        time.sleep(.02)


def reject_disconnect(port):
    """Only the live host inherits the shim. A successful retry consumes its second marker."""
    with Path("/test/reject-disconnect").open("x") as stream:
        stream.write(port)


def check_retry(port):
    assert not Path("/test/reject-disconnect").exists(), f"{port} disconnect fault not hit"
    assert not Path("/test/await-disconnect").exists(), f"{port} disconnect not retried"
    await_links(port, set())


def click_failure(peer, folder, port):
    # Session setup normally connects Click to both speakers. Make these links
    # temporary for the next count-in, inside the synthetic graph only.
    graph = connections()
    click, = [name for name in graph if name.startswith("DAW Lab:Click/")]
    for sink in graph[click]:
        sp.run(["jack_disconnect", click, sink], check=True, timeout=5)
    await_links(click, set())
    call = peer.call
    before = call("session.snapshot")
    rows = call("session.regions")
    revision = peer.rev
    saved = (folder / "Base.ardour").read_bytes()
    journal = folder / ".dawlab-recording.json"
    assert journal.is_symlink() and not journal.exists()
    identity = journal.lstat()
    reject_disconnect(click)
    try:
        call("take.start", {"input": port, "track": "", "lead": "count"}, 0, error="record_journal_failed")
    finally:
        # Even a failed cleanup must not leave a capture for Stop to commit.
        status = call("transport.stop")
        assert journal.is_symlink() and os.path.samestat(identity, journal.lstat())
        assert os.readlink(journal) == "missing-target" and not journal.exists()
        assert (folder / "Base.ardour").read_bytes() == saved and peer.rev == revision
    check_retry(click)
    assert status["stopped"] and not status["record_enabled"] and not status["recording"], status
    assert status["sample"] == START and call("session.regions") == rows
    restored = call("session.snapshot")
    assert restored["tracks"] == before["tracks"] and not (folder / "Base.pending").exists()
    if not before["dirty"]:
        assert not restored["dirty"]
    for sink in graph[click]:
        sp.run(["jack_connect", click, sink], check=True, timeout=5)
    await_links(click, graph[click])
    print("PASS count-in journal conflict, click disconnect retried, Stop preserved foreign symlink", flush=True)


def replaced_journal(peer, folder):
    # Isolate this deliberately unresolved recovery case from the good takes.
    case = Path("/test/replaced/Base")
    shutil.copytree(folder, case)
    host = peer(case / "Base.ardour", "--live", fault=True)
    port, = host.call("live.ports")["inputs"]
    before = host.call("session.regions")
    host.call("transport.seek", START)
    assert host.call("take.start", port, 0)["transport"]["recording"]
    journal = case / ".dawlab-recording.json"
    previous = case.parent / "own.json"
    journal.rename(previous)  # Keep the original inode alive.
    foreign = b'{"external":"must survive"}\n'
    with journal.open("xb") as stream:
        stream.write(foreign)
    identity = journal.lstat()
    assert not os.path.samestat(identity, previous.stat())
    time.sleep(.25)
    revision = host.rev
    host.call("take.finish", error="recovery_required")
    assert host.rev == revision + 1
    status = host.call("transport.status")
    assert status["stopped"] and not status["record_enabled"] and not status["recording"], status
    after = host.call("session.regions")
    assert len(after) == len(before) + 1 and all(row in after for row in before)
    take, = [row for row in after if row not in before]
    assert take["length"] > 0 and take["start"] == START
    assert os.path.samestat(identity, journal.lstat()) and journal.read_bytes() == foreign
    host.close()
    assert os.path.samestat(identity, journal.lstat()) and journal.read_bytes() == foreign
    saved = ET.parse(case / "Base.ardour")
    assert {r.attrib["id"] for r in saved.findall("Playlists/Playlist/Region")} == {str(r["id"]) for r in after}
    print("PASS take.finish reported recovery_required and preserved replacement journal", flush=True)


def checkpoint_failure(peer, folder, port):
    """Refuse an unprotected start before rolling. Retry in the same process."""
    call = peer.call
    before = call("session.regions")
    path = folder / "Base.ardour"
    original = path.read_bytes()
    journal = folder / ".dawlab-recording.json"
    pending = folder / "Base.pending"
    failed = Path("/test/reject-pending")
    call("transport.seek", START)
    snapshot = call("session.snapshot")
    revision = peer.rev
    for target in [port, {"input": port, "track": "", "lead": "count"},
                   {"input": port, "track": "", "lead": "half"}]:
        failed.touch(exist_ok=False)
        try:
            call("take.start", target, 0, error="record_checkpoint_failed")
        finally:
            assert not failed.exists(), "publication failure was not exercised"
        status = call("transport.status")
        assert status["stopped"] and not status["record_enabled"] and not status["recording"], status
        assert status["sample"] == START and status["capture_xruns"] == 0
        assert peer.rev == revision and call("session.regions") == before
        assert call("session.snapshot")["tracks"] == snapshot["tracks"]
        assert not journal.exists() and not pending.exists() and not (folder / "Base.tmp").exists()
        assert path.read_bytes() == original
    # A name collision must not cause the cleanup of somebody else's journal.
    journal.symlink_to("missing-target")
    call("take.start", port, 0, error="record_journal_failed")
    assert journal.is_symlink() and os.readlink(journal) == "missing-target"
    assert call("session.snapshot")["tracks"] == snapshot["tracks"]
    assert path.read_bytes() == original and peer.rev == revision
    click_failure(peer, folder, port)
    journal.unlink()
    assert call("take.start", port, 0)["transport"]["recording"]
    assert pending.is_file() and journal.is_file()
    time.sleep(.25)
    result = call("take.finish")["transport"]
    assert result["stopped"] and not result["record_enabled"] and not result["capture_xruns"]
    rows = call("session.regions")
    assert len(rows) == len(before) + 1 and not journal.exists() and not pending.exists()
    fresh, = [r for r in rows if r not in before]
    target = {"track": fresh["track_id"], "input": port}
    # Refusal while reusing the armed track must not remove the good take
    # or leave its temporary input, monitoring choice or meter changed.
    call("transport.seek", START)
    saved = path.read_bytes()
    state = call("session.snapshot")
    armed_before = state["tracks"]
    track, = [row for row in armed_before if row["id"] == target["track"]]
    endpoint = f"DAW Lab:{track['name']}/audio_in 1"
    await_links(endpoint, set())
    reject_disconnect(endpoint)
    revision = peer.rev
    failed.touch(exist_ok=False)
    call("take.start", target, 0, error="record_checkpoint_failed")
    check_retry(endpoint)
    print("PASS existing track disconnect retried after pending failure", flush=True)
    assert not failed.exists() and not pending.exists() and not journal.exists()
    restored = call("session.snapshot")
    assert restored["tracks"] == armed_before and peer.rev == revision
    if not state["dirty"]:
        assert not restored["dirty"]
    assert path.read_bytes() == saved and call("session.regions") == rows
    assert not call("transport.status")["record_enabled"]
    assert call("take.start", target, 0)["transport"]["recording"]
    time.sleep(.25)
    result = call("take.finish")["transport"]
    assert result["stopped"] and not result["capture_xruns"]
    after = call("session.regions")
    assert len(after) == len(before) + 2 and not journal.exists() and not pending.exists()
    assert sum(r["track_id"] == target["track"] for r in after) == 2
    print("PASS pending publication rejected for normal, count-in, pre-roll and existing track, "
          "unowned journal preserved, retry in same host", flush=True)
    return after


def persistent_disconnect(peer, folder, port):
    """Both teardown attempts fail. Stop and close must not commit another take."""
    call = peer.call
    before = call("session.regions")
    call("transport.seek", START)
    assert call("take.start", port, 0)["transport"]["recording"]
    time.sleep(.25)
    assert call("take.finish")["transport"]["stopped"]
    rows = call("session.regions")
    take, = [r for r in rows if r not in before]
    call("transport.seek", START)
    state = call("session.snapshot")
    track, = [row for row in state["tracks"] if row["id"] == take["track_id"]]
    endpoint = f"DAW Lab:{track['name']}/audio_in 1"
    await_links(endpoint, set())
    revision = peer.rev
    saved = (folder / "Base.ardour").read_bytes()
    marker = Path("/test/reject-pending")
    marker.touch(exist_ok=False)
    with Path("/test/reject-all-disconnects").open("x") as stream:
        stream.write(endpoint)
    call("take.start", {"input": port, "track": track["id"]}, 0, error="record_restore_failed")
    attempts = Path("/test/disconnect-attempts").read_bytes()
    assert not marker.exists() and attempts.count(b"x") >= 2, attempts
    status = call("transport.stop")
    assert status["stopped"] and not status["record_enabled"] and not status["recording"], status
    assert status["sample"] == START and call("session.regions") == rows and peer.rev == revision
    restored = call("session.snapshot")
    assert restored["tracks"] == state["tracks"]
    remaining = connections()[endpoint]
    if remaining:
        assert remaining == {port} and restored["dirty"], (remaining, restored)
    for name in (".dawlab-recording.json", "Base.pending", "Base.tmp", "Base.reclog"):
        assert not os.path.lexists(folder / name), name
    # Leave the fault in place through normal session.close. Do not mask a
    # stuck input by reconnecting, forcefully disconnecting or killing the host.
    assert (folder / "Base.ardour").read_bytes() == saved
    print("PASS repeated disconnect fault reported", len(attempts), "input still connected", bool(remaining), flush=True)
    return rows, saved


def exercise(peer, quantum):
    folder = Path("/test/Base")
    assert not Path("/dev/snd").exists() and os.environ["XDG_RUNTIME_DIR"] == "/test/runtime"
    mode, count, regions = json.loads(Path("/test/capture-commit-test").read_text())
    path = folder / "Base.ardour"
    (folder / ".dawlab-copy-v1").write_text(path.name)
    if mode == "fail-orphans":
        import runpy
        return runpy.run_path("/orphan_tracks.py")["run_host"](peer, quantum, count)
    engine = peer(path, "--live", fault=mode.startswith("fail"))
    port, = engine.call("live.ports")["inputs"]
    assert engine.call("session.snapshot")["block_size"] == quantum
    if mode == "fail-pending":
        rows = checkpoint_failure(engine, folder, port)
    elif mode == "fail-restore":
        rows, saved = persistent_disconnect(engine, folder, port)
    elif mode == "series":
        rows = series(engine.call, port, count, regions)
    else:
        rows = record(engine.call, folder, mode, port)
    engine.close()
    if mode == "fail-restore":
        assert path.read_bytes() == saved
        deadline = time.monotonic() + 4
        while any(name.startswith("DAW Lab:") for name in connections()):
            assert time.monotonic() < deadline, "Engine ports survived close"
            time.sleep(.02)
    verifier = peer(path, "--verify")
    assert by_id(rows) == by_id(verifier.call("session.regions"))
    verifier.close()
    print("PASS reopen", len(rows), flush=True)
    if mode == "fail-pending":
        replaced_journal(peer, folder)
