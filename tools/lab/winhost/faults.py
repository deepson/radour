# SPDX-License-Identifier: GPL-3.0-or-later
"""Real libardour capture, Windows VST, ACE and export in private namespaces."""
import array
import hashlib
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess as sp
import tempfile
import time

from test_live import Peer
from dry_trace import inspect as dry_trace

HOST = Path("/kit/GPUI/host")
LEVELS = [.25, .5]
FRAMES = 768000
MODULES = ("ClickProbe.dll", "ClickProbe3.vst3")
ACE = "urn:ardour:a-reverb"


def duplicate(source):
    target = Path(tempfile.mkdtemp(dir="/tmp"))/"Studio"
    shutil.copytree(source.parent, target)
    (target/".dawlab-copy-v1").write_text(source.name)
    return target/source.name


def open_peer(session, live):
    p = Peer.__new__(Peer)
    env = dict(os.environ, DAWLAB_HOST_LIVE="1", DAWLAB_HOST_DATA_HOME=os.environ["XDG_DATA_HOME"])
    if os.environ.get("TEST_FAULTS") not in ("native", "native-late", "dry"):
        env["DAWLAB_WINDOWS_DATA_HOME"] = os.environ["XDG_DATA_HOME"]
    p.p = sp.Popen([HOST/"dawlab-engine", session, "--live" if live else "--verify"], env=env,
                   stdin=sp.PIPE, stdout=sp.PIPE)
    p.n = p.rev = 0
    p.token = ""
    hello = p.call("hello")
    assert ("export.start" in hello["ops"]) == (not live), hello["ops"]
    p.call("session.open" if live else "session.open_render_copy")
    return p


def master(p):
    return next(row for row in p.call("music.snapshot")["console"] if row["name"] == "Master")


def slots(p, native=False):
    if native:
        return [s for s in master(p)["slots"] if s["uri"] == ACE]
    return [s for s in master(p)["slots"] if s["windows"]]


def levels(p, native=False):
    return [s["controls"][0]["value"] for s in slots(p, native)]


def set_gain(p, index, value, native=False):
    item = slots(p, native)[index]
    p.call("console.edit", dict(op="console.value", route=master(p)["id"], slot=item["id"],
                                index=item["controls"][0]["index"], value=value))
    deadline = time.monotonic() + 1
    while levels(p, native)[index] != value:
        assert time.monotonic() < deadline, (index, value, slots(p, native))
        time.sleep(.025)


def fixture(native=False):
    session = duplicate(Path("/examples/Studio/Studio.ardour"))
    p = open_peer(session, True)
    if native:
        assert "native_audio" not in p.call("transport.status")
        uris = [ACE, ACE]
    else:
        effects = p.call("music.snapshot")["effects"]
        uris = []
        for fmt in ("Windows VST2", "Windows VST3"):
            effect, = [e for e in effects if e.get("format") == fmt]
            uris.append(effect["uri"])
    for uri in uris:
        p.call("console.edit", dict(op="console.insert", route=master(p)["id"], uri=uri, post=False))
    for i, value in enumerate(LEVELS):
        set_gain(p, i, value, native)
    assert levels(p, native) == LEVELS, levels(p, native)
    p.call("session.save")
    p.close()
    return session


def targets(grouped):
    # Only the two generated modules in our PID namespace. Never signal a
    # caller-selected PID, another prefix or any processes by name alone.
    assert Path(__file__) == Path("/winhost/faults.py") and Path.cwd() == Path("/test")
    assert os.environ["HOME"] == "/test/home" and not Path("/dev/snd").exists()
    assert Path("/proc/1/root/test/v2/ClickProbe.dll").samefile("/test/v2/ClickProbe.dll")
    result = {}
    for maps in Path("/proc").glob("[0-9]*/maps"):
        try:
            text = maps.read_text(errors="replace")
            if "/kit/GPUI/host/dawlab-wine.exe.so" not in text:
                continue
            for key in MODULES:
                if "/" + key in text:
                    assert key not in result, result
                    result[key] = int(maps.parent.name)
        except (FileNotFoundError, ProcessLookupError, PermissionError):
            continue
    assert set(result) == set(MODULES) and len(set(result.values())) == (1 if grouped else 2), result
    return result


def native_targets(p):
    # Never accept a PID from argv or a session. Exactly two workers in this
    # fixture must belong to this particular child engine in the private PID ns.
    assert Path(__file__) == Path("/winhost/faults.py") and Path.cwd() == Path("/test")
    assert os.environ["HOME"] == "/test/home" and not Path("/dev/snd").exists()
    worker = HOST/"dawlab-native-worker"
    assert Path("/proc/1/root/kit/GPUI/host/dawlab-native-worker").samefile(worker)
    parent = Path("/proc", str(p.p.pid))
    assert (parent/"exe").samefile(HOST/"dawlab-engine")
    ids = set()
    for children in (parent/"task").glob("*/children"):
        try:
            ids.update(map(int, children.read_text().split()))
        except FileNotFoundError:
            pass
    ids = [pid for pid in sorted(ids) if Path("/proc", str(pid), "exe").exists()
           and Path("/proc", str(pid), "exe").samefile(worker)]
    assert len(ids) == 2, ids
    return {"ACE": ids[0], "neighbor": ids[1]}


def inject(pid, sig):
    fd = os.pidfd_open(pid)
    try:
        signal.pidfd_send_signal(fd, sig)
    finally:
        os.close(fd)


def close_faulted(p, pid, sig, grouped):
    # A group detaches and normally exits once all clients disconnect. A
    # SIGSTOPed group cannot run that cleanup. Hold the original pidfd and
    # clean up only this test process, *after* verifying engine shutdown.
    if not grouped or sig != signal.SIGSTOP:
        p.close()
        return
    fd = os.pidfd_open(pid)
    try:
        p.close()
        try:
            signal.pidfd_send_signal(fd, signal.SIGKILL)
        except ProcessLookupError:
            pass
    finally:
        os.close(fd)


def read_pcm(path):
    data = sp.check_output(["ffmpeg", "-loglevel", "error", "-i", path, "-f", "f32le", "-"])
    return array.array("f", data)


def check_samples(actual, reference, label):
    assert len(actual) == len(reference), (label, len(actual), len(reference))
    if actual == reference:
        return
    first = next(i for i, (a, b) in enumerate(zip(actual, reference)) if a != b)
    last = next(i for i in reversed(range(len(reference))) if actual[i] != reference[i])
    count = sum(a != b for a, b in zip(actual, reference))
    peak = max(abs(a - b) for a, b in zip(actual, reference))
    raise AssertionError((label, "differing samples", count, "first frame/channel", divmod(first, 2),
                          "last", divmod(last, 2), "expected", reference[first], "actual", actual[first],
                          "maximum difference", peak, "hashes", hashlib.sha256(reference).hexdigest(),
                          hashlib.sha256(actual).hexdigest()))


def render(session, fault=None, grouped=False, pause=False, native=False):
    f = duplicate(session)
    p = open_peer(f, False)
    assert levels(p, native) == LEVELS, levels(p, native)
    if pause:
        fault = (MODULES[0], signal.SIGSTOP)
    if fault:
        module, sig = fault
        pid = (native_targets(p) if native else targets(grouped))[module]
    job = p.call("export.start", dict(start=0, end=FRAMES, format="wav", bits=32, normalize=False,
                                      dither=False, peak=-1., label="Fault", routes=[]))
    sent = 0
    deadline = time.monotonic() + 30
    while job["state"] == "running":
        if fault and not sent and FRAMES//4 <= job["done"] < FRAMES:
            sent = job["done"]
            inject(pid, sig)
            if pause:
                time.sleep(.05)
                inject(pid, signal.SIGCONT)
        assert time.monotonic() < deadline, job
        job = p.call("export.poll")
        time.sleep(.001)
    if pause:
        assert sent, job
    elif fault:
        reason = "native_host_failed" if native else "windows_host_failed"
        assert sent and job["state"] == "failed" and job.get("reason") == reason, (sent, job)
        assert not job.get("files") and not (f.parent/"export/Fault").exists(), job
        print("PASS export rejected", module, sig.name, sent, job["reason"], flush=True)
        close_faulted(p, pid, sig, grouped)
        return
    assert job["state"] == "finished", job
    p.close()
    samples = read_pcm(f.parent/"export"/job["folder"]/job["files"][0])
    assert len(samples) == 2*FRAMES and max(samples) > .0001
    return samples


def position(source):
    source.stdin.write("?")
    source.stdin.flush()
    xruns, frames = map(int, source.stdout.readline().split())
    return xruns, frames


def record(session, fault, grouped, source, resume=False, series=None):
    native = bool(fault and fault[0] == "ACE")
    field = "native_audio" if native else "windows_audio"
    if fault:
        module, sig = fault
    f = duplicate(session)
    audio = f.parent/"interchange/Studio/audiofiles"
    original = set(audio.iterdir())
    p = open_peer(f, True)
    assert levels(p, native) == (LEVELS if fault else [])
    before = p.call("session.regions")
    port, = p.call("live.ports")["inputs"]
    hosts = native_targets(p) if native else targets(grouped) if fault else {}
    p.call("transport.seek", 0)
    start_xruns, start_frame = position(source)
    assert p.call("take.start", port, 0)["transport"]["recording"]
    time.sleep(.35)
    middle = p.call("transport.status")
    assert middle["recording"] and middle["sample"] > 0
    if fault:
        counts = middle[field]
        if native:
            assert counts["instances"] == 2, counts
        assert counts["failed"] == 0, counts
    else:
        assert "windows_audio" not in middle
    mid_xruns, mid_frame = position(source)
    if fault:
        inject(hosts[module], sig)
        if resume:
            assert sig == signal.SIGSTOP and not grouped and module in ("ACE", MODULES[1])
            time.sleep(.025)
            inject(hosts[module], signal.SIGCONT)
            time.sleep(.14)
            recovered = p.call("transport.status")[field]
            assert recovered["failed"] == 0 and recovered["skipped"] > counts["skipped"], recovered
    time.sleep(.45)
    end = p.call("transport.status")
    assert end["recording"] and end["sample"] > middle["sample"] + 12000
    if fault:
        after = end[field]
        assert after["failed"] == (0 if resume else 2 if grouped else 1), after
        assert after["skipped"] > counts["skipped"] and after["late"] >= counts["late"], after
        if resume:
            assert recovered["skipped"] == after["skipped"], (recovered, after)
        print("PASS visible during recording", after, flush=True)
    result = p.call("take.finish")
    last_xruns, last_frame = position(source)
    take_counts = result["transport"].get("capture_plugins", {})
    if fault:
        calls = take_counts["ace" if native else "vst"]
        # The injected stall happened after the middle poll. The take
        # summary must include it even if the worker has since recovered.
        assert calls["skipped"] >= after["skipped"] - counts["skipped"] > 0, (calls, counts, after)
        assert calls["late"] >= after["late"] - counts["late"], (calls, counts, after)
        assert calls["failed"] == after["failed"], (calls, after)
        print("PASS take counters", take_counts, flush=True)
    else:
        assert not take_counts, take_counts
    print("JACK source at injection/end", mid_frame-start_frame, last_frame-start_frame,
          "source xruns", mid_xruns-start_xruns, last_xruns-start_xruns,
          "transport", middle["sample"], end["sample"],
          "capture xruns at injection/end", middle["capture_xruns"], result["transport"]["capture_xruns"], flush=True)
    # Still inspect the file after an xrun. A period overrun and an actual
    # discontinuity in recorded PCM must be reported independently.
    capture_xruns = result["transport"]["capture_xruns"]
    rows = p.call("session.regions")
    assert len(rows) == len(before) + 1
    row, = [r for r in rows if r["id"] not in {b["id"] for b in before}]
    if native:
        assert Path("/proc", str(hosts["neighbor"]), "exe").samefile(HOST/"dawlab-native-worker")
        # Both sets of controls still belong to libardour after DSP loss.
        for i in range(2):
            set_gain(p, i, .75, True)
            set_gain(p, i, LEVELS[i], True)
    elif fault:
        displays = [s["controls"][0]["display"] for s in slots(p)]
        failed = [d == "VST ERR" for d in displays]
        assert failed == [not resume and (grouped or m == module) for m in MODULES], displays
        print("PASS failed slots visible", failed, flush=True)
        if resume:
            set_gain(p, 1, .625)
            set_gain(p, 1, LEVELS[1])
    if fault and not grouped and not native:
        neighbor = 1-MODULES.index(module)
        assert Path("/proc", str(hosts[MODULES[neighbor]]), "maps").exists()
        set_gain(p, neighbor, .75)
        assert levels(p)[neighbor] == .75
        set_gain(p, neighbor, LEVELS[neighbor])
    if fault:
        close_faulted(p, hosts[module], sig, grouped)
    else:
        p.close()
    path, = [x for x in set(audio.iterdir())-original if x.suffix.lower() == ".wav"]
    data = read_pcm(path)
    assert row["length"] > 24000 and row["offset"] + row["length"] <= len(data), (row, len(data))
    trace = dry_trace(data)
    trace.update(engine_xruns=capture_xruns, source_xruns=last_xruns-start_xruns,
                 sha256=hashlib.sha256(data).hexdigest())
    ok = not trace["events"] and trace["wrong"] == capture_xruns == trace["source_xruns"] == 0
    print("DRY", json.dumps(dict(trace, ok=ok), sort_keys=True), flush=True)
    if series is not None:
        # A red capture must stay red, but still check reopening, recovery
        # and export protection before failing the complete series.
        series.append(ok)
    else:
        assert ok, trace
    if ok:
        print("PASS dry WAV", (module, sig.name) if fault else "control", len(data), "samples",
              "xruns", capture_xruns, "hosts", hosts, "sha256", trace["sha256"], flush=True)
    # Check the auto-saved copy itself, including the recovered processor
    # state, then mute just the new take to compare to the pre-fault mix.
    reopened = open_peer(f, True)
    assert levels(reopened, native) == (LEVELS if fault else []), levels(reopened, native)
    if fault:
        assert reopened.call("transport.status")[field]["failed"] == 0
    assert row in reopened.call("session.regions")
    reopened.call("mixer.mute", row["track_id"], True)
    reopened.call("session.save")
    reopened.close()
    return f


def check_exceptions(directory, session, reference, source):
    settings = directory/"host.json"
    base = dict(group=2, realtime=False)
    settings.write_text(json.dumps(base))
    both = open_peer(duplicate(session), True)
    assert levels(both) == LEVELS
    classes = [s["uri"] for s in slots(both)]
    assert len(set(classes)) == 2 and all(classes)
    targets(True)
    both.close()
    series = []
    for i, module in enumerate(MODULES):
        # Keep grouping enabled for the other class. Each new engine,
        # including the export copy, must respect this one local exception.
        config = dict(base, exceptions={classes[i]: 0})
        settings.write_text(json.dumps(config))
        for sig in (signal.SIGKILL, signal.SIGSTOP):
            fault = (module, sig)
            saved = record(session, fault, False, source, series=series)
            assert render(saved) == reference, "isolated recovery changed mix"
            render(saved, fault, False)
            assert render(saved) == reference, "isolated retry changed mix"
            assert json.loads(settings.read_bytes()) == config
            print("PASS isolated exception", module, sig.name, "neighbor and exact PCM", len(reference), flush=True)
    settings.write_text(json.dumps(base))
    both = open_peer(duplicate(session), True)
    assert levels(both) == LEVELS
    targets(True)
    both.close()
    print("PASS grouping restored after removing exception", flush=True)
    assert len(series) == 4 and all(series), ("dry WAV or XRUN", series)


def exercise(directory, mode):
    if (Path(__file__) != Path("/winhost/faults.py") or Path.cwd() != Path("/test")
            or os.environ["HOME"] != "/test/home" or Path("/dev/snd").exists()):
        raise RuntimeError("private fixture only")
    quantum = os.environ["TEST_QUANTUM"]
    assert int(quantum) in (64, 128, 256, 512, 1024)
    if mode in ("v3-late", "native-late"):
        assert int(quantum) <= 512, "25 ms test pulse needs a sufficiently short quantum"
    print("Private JACK quantum", quantum, flush=True)
    if mode == "dry":
        session = duplicate(Path("/examples/Studio/Studio.ardour"))
    elif mode in ("native", "native-late"):
        session = fixture(native=True)
        reference = render(session, native=True)
        directory.mkdir(parents=True, exist_ok=True)
        (directory/"host.json").write_text('{"isolate_reverb":true}')
        check_samples(render(session, native=True), reference, "isolated ACE changed reference mix")
        print("PASS direct/isolated ACE render", len(reference), hashlib.sha256(reference).hexdigest(), flush=True)
    else:
        (directory/"host.json").write_text('{"group":0,"realtime":false}')
        result = json.loads(sp.check_output([HOST/"dawlab-windows", "--sync"]))
        assert result["activated"] and result["count"] == 2, result
        session = fixture()
        reference = render(session)
        print("reference PCM", hashlib.sha256(reference).hexdigest(), flush=True)
        if mode == "all":
            assert render(session, pause=True) == reference
            print("PASS offline 50 ms delay, live flag in parent, exact PCM", flush=True)
    with sp.Popen(["/test/dry-input", quantum], stdin=sp.PIPE, stdout=sp.PIPE, text=True) as source:
        output = source.stdout.readline().strip()
        assert output == "dry-oracle:signal", output
        sp.run(["pw-link", output, "synthetic-input:input_MONO"], check=True, timeout=5)
        try:
            if mode == "dry":
                count = int(os.environ.get("TEST_DRY_TAKES", 1))
                assert 1 <= count <= 20
                series = []
                for i in range(count):
                    print("RUN dry control", i+1, "of", count, flush=True)
                    record(session, None, False, source, series=series)
                assert len(series) == count and all(series), series
                return
            if mode == "native-late":
                saved = record(session, ("ACE", signal.SIGSTOP), False, source, resume=True)
                check_samples(render(saved, native=True), reference, "late ACE changed the recovered mix")
                print("PASS ACE resumed during capture, controls, dry WAV and exact render", flush=True)
                return
            if mode == "v3-late":
                saved = record(session, (MODULES[1], signal.SIGSTOP), False, source, resume=True)
                assert render(saved) == reference, "late VST3 changed the recovered mix"
                print("PASS VST3 resumed during capture, controls, dry WAV and exact render", flush=True)
                return
            if mode == "exceptions":
                check_exceptions(directory, session, reference, source)
                return
            if mode == "native":
                for sig in (signal.SIGKILL, signal.SIGSTOP):
                    fault = ("ACE", sig)
                    saved = record(session, fault, False, source)
                    assert render(saved, native=True) == reference, "recovered recording changed reference mix"
                    render(saved, fault, native=True)
                    assert render(saved, native=True) == reference, "recovered export changed reference mix"
                    print("PASS ACE", sig.name, "restored slots and exact PCM", len(reference), flush=True)
                return
            series = []
            for grouped in (False, True):
                if grouped:
                    (directory/"host.json").write_text('{"group":2,"realtime":false}')
                for module in MODULES[:1] if grouped else MODULES:
                    for sig in (signal.SIGKILL, signal.SIGSTOP):
                        name = ("group" if grouped else "v2" if module == MODULES[0] else "v3")
                        name += "-crash" if sig == signal.SIGKILL else "-hang"
                        if mode not in ("all", name) and not (grouped and mode == "group"):
                            continue
                        print("RUN", name, flush=True)
                        fault = (module, sig)
                        saved = record(session, fault, grouped, source, series=series)
                        assert render(saved) == reference, "recovered recording changed reference mix"
                        render(saved, fault, grouped)
                        assert render(saved) == reference, "recovered export changed reference mix"
                        print("PASS", name, "restored slots and exact PCM", len(reference), flush=True)
            assert len(series) == (6 if mode == "all" else 2 if mode == "group" else 1)
            assert all(series), ("dry WAV or XRUN", series)
        finally:
            source.stdin.close()
