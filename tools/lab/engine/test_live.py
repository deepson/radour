# SPDX-License-Identifier: GPL-3.0-or-later
"""BACK-02, REC-02/03/08, HOST-04. Isolated JACK graph, working copy, stock readback."""
import argparse
from copy import deepcopy
import json
import os
from pathlib import Path
import random
import shutil
import struct
import subprocess as sp
import sys
import tempfile
import time
import wave
import xml.etree.ElementTree as ET


def arrangement(folder, tracks, regions, ace):
    path = folder / "Base.ardour"
    xml = ET.parse(path)
    routes = xml.find("Routes")
    playlists = xml.find("Playlists")
    track = routes.find("Route[@audio-playlist]")
    playlist = playlists.find("Playlist")
    title = track.get("name")
    seed = playlist.find("Region")
    playlist.remove(seed)
    serial = 10000
    for i in range(tracks):
        route = deepcopy(track)
        name = f"Studio {i + 1}"
        for node in route.iter():
            if node.get("id"):
                serial += 1
                node.set("id", str(serial))
            for k, v in node.items():
                if title in v:
                    node.set(k, v.replace(title, name))
        route.find("PresentationInfo").set("order", str(i+1))
        if i and tracks > 1:
            route.find("Controllable[@name='mute']").set("value", "1")
            route.find("MuteMaster").set("muted", "1")
        serial += 1
        pl = deepcopy(playlist)
        pl.attrib.update({"id": str(serial), "orig-track-id": route.get("id"), "name": name + ".1"})
        route.set("audio-playlist", str(serial))
        for n in range(regions):
            serial += 1
            r = deepcopy(seed)
            start = n * 96037 // regions
            end = (n+1) * 96037 // regions
            r.attrib.update({"id": str(serial), "start": f"a{start*5880}", "name": f"Cue {n}",
                             "length": f"a{(end-start)*5880}@a{start*5880}"})
            pl.append(r)
        routes.append(route)
        playlists.append(pl)
        if ace and not i:
            # A real, wet stereo insert. Make sure the live path does not bypass it.
            fx = ET.fromstring("""
            <Processor id="9000" name="ACE Reverb" active="1" type="lv2" unique-id="urn:ardour:a-reverb" count="1" custom="0">
             <ConfiguredInput><Channels type="audio" count="2"/></ConfiguredInput>
             <ConfiguredOutput><Channels type="audio" count="2"/></ConfiguredOutput>
             <InputMap-0><Channelmap type="audio" from="0" to="0"/><Channelmap type="audio" from="1" to="1"/></InputMap-0>
             <OutputMap-0><Channelmap type="audio" from="0" to="0"/><Channelmap type="audio" from="1" to="1"/></OutputMap-0>
             <lv2><Port symbol="blend" value="1"/><Port symbol="roomsz" value="0.625"/><Port symbol="enable" value="1"/></lv2>
            </Processor>""")
            route.insert(list(route).index(route.find("Processor[@type='amp']")), fx)
    routes.remove(track)
    playlists.remove(playlist)
    for port in routes.findall("./Route/IO/Port"):
        for conn in port.findall("Connection"):
            if title in conn.get("other", ""):
                port.remove(conn)
    xml.getroot().set("id-counter", str(serial + 1))
    xml.write(path, encoding="utf-8")
    rng = random.Random(519)
    with wave.open(str(folder/"interchange/Base/audiofiles/Signal.wav"), "wb") as stream:
        stream.setparams((2, 2, 48000, 96037, "NONE", "not compressed"))
        stream.writeframes(b"".join(struct.pack("<hh", rng.randint(-12000, 12000), 0) for _ in range(96037)))


class Peer:
    def __init__(self, path, mode, *, fault=False):
        env = {"XDG_RUNTIME_DIR": "/test/runtime"}
        if fault:
            assert Path("/test/capture-commit-test").is_file() and not Path("/dev/snd").exists()
            env["LD_PRELOAD"] = "/write-fault.so"
        self.p = sp.Popen(["/host/dawlab-engine", path, mode], env=env,
                          stdin=sp.PIPE, stdout=sp.PIPE)
        self.n = self.rev = 0
        self.token = ""
        self.call("hello")
        self.call("session.open" if mode == "--live" else "session.open_offline")

    def call(self, op, *args, error=None):
        data = [1, self.n, self.token, self.rev, op, *args]
        self.p.stdin.write(json.dumps(data).encode()+b"\n")
        self.p.stdin.flush()
        self.n += 1
        row = self.p.stdout.readline()
        assert row, (op, self.p.poll())
        reply = json.loads(row)
        assert reply.get("error") == error, (op, reply.get("error"), error)
        self.token = reply["version"]["instance"]
        self.rev = reply["version"]["revision"]
        return reply.get("result")

    def close(self):
        self.call("session.close")
        assert self.p.wait(timeout=6) == 0


def links():
    return sp.check_output(["jack_lsp", "-c"], text=True, timeout=5)


def two_sinks(config):
    return config.replace("context.objects = [", """
context.objects = [
 { factory = adapter args = {
    factory.name = support.null-audio-sink node.name = headphones
    node.description = Headphones media.class = Audio/Sink audio.position = [ FL FR ]
    adapter.auto-port-config = { mode = dsp monitor = true position = preserve }
 } }""")


def series(p, port, q):
    """Vary the request phase relative to the JACK cycle with transport stopped."""
    c = p.call
    before = len(c("session.regions"))
    times = []
    initial = c("transport.status")["xruns"]
    for k in range(24):
        c("transport.seek", 12502)
        time.sleep(.010 + .001 * (k % 11))
        started = time.monotonic()
        assert c("take.start", port, q)["transport"]["recording"]
        times.append(round(1000 * (time.monotonic() - started)))
        time.sleep(.15)
        assert c("transport.status")["recording"]
        result = c("take.finish")
        assert result["transport"]["capture_xruns"] == 0, (k, result["transport"])
        rows = c("session.regions")
        assert len(rows) == before + k + 1
        row = rows[-1]
        assert (row["start"], row["offset"]) == (12502, q) and row["length"] >= 4096
        c("mixer.mute", row["track_id"], True)
    c("session.save")
    total = c("transport.status")["xruns"]
    print("PASS 24 takes, capture xruns 0, total xruns before/after", initial, total,
          "prepare range ms", min(times), max(times), flush=True)


def capture(q, tracks, regions, ace, duration, repeat):
    folder = Path("/test/Base")
    path = folder / "Base.ardour"
    (folder / ".dawlab-copy-v1").write_text(path.name)
    start = time.monotonic()
    p = Peer(path, "--live")
    c = p.call
    ports = c("live.ports")
    assert ports["plugins"] == int(ace)
    port, = ports["inputs"]
    assert len(ports["pairs"]) == 2, ports
    headset, = [pair for pair in ports["pairs"] if "headphones" in pair[0].lower()]
    speakers, = [pair for pair in ports["pairs"] if pair != headset]
    c("live.output", headset[0], speakers[1], error="no_output")
    for pair, old in ((headset, speakers), (speakers, headset)):
        assert c("live.output", *pair)["active_output"] == pair
        wiring = links().splitlines()
        for ch, output in enumerate(pair, 1):
            i = wiring.index(f"DAW Lab:Master/audio_out {ch}")
            assert wiring[i+1].strip() == output and ("   "+old[ch-1]) not in wiring
    print("PASS switching JACK stereo pairs", flush=True)
    if repeat:
        series(p, port, q)
        rows = c("session.regions")
        p.close()
        verifier = Peer(path, "--verify")
        assert sorted(rows,key=lambda a:a["id"]) == sorted(verifier.call("session.regions"),key=lambda a:a["id"])
        verifier.close()
        return
    original = c("session.snapshot")
    track = original["tracks"][0]
    assert original["block_size"] == q and track["mute_writable"] and not track["muted"]
    assert c("mixer.mute", track["id"], True)["tracks"][0]["muted"]
    assert not c("mixer.undo")["tracks"][0]["muted"]
    assert c("mixer.redo")["tracks"][0]["muted"]
    assert not c("mixer.undo")["tracks"][0]["muted"]
    c("mixer.mute", track["id"], 1, error="invalid")
    original_auto = original["transport"]["auto_play"]
    assert c("transport.auto_play", not original_auto)["transport"]["auto_play"] != original_auto
    assert c("mixer.undo")["transport"]["auto_play"] == original_auto
    count = tracks * regions
    before = c("session.regions")
    assert len(before) == count
    print("open", tracks, count, "ms", round((time.monotonic()-start)*1000), flush=True)
    assert tracks > 1 or ("   "+port) not in links()
    c("take.start", "missing", 0, error="no_input")
    c("take.start", port, 24001, error="invalid")
    c("transport.play")
    c("live.output", *headset, error="stop_first")
    time.sleep(.28)
    assert c("transport.status")["rolling"]
    assert c("transport.stop")["sample"] > 0
    previous = before
    for i, pos in enumerate((12001, 42002, 91003)):
        c("transport.seek", pos)
        start = time.monotonic()
        arm = c("take.start", port, q)
        print("prepare ms", round((time.monotonic()-start)*1000), flush=True)
        assert arm["transport"]["recording"]
        c("session.save", error="record_armed")
        c("live.output", *headset, error="record_armed")
        c("mixer.mute", track["id"], True, error="record_armed")
        c("transport.auto_play", False, error="record_armed")
        time.sleep(duration if i==2 else .65)
        paused = c("transport.status")
        assert paused["recording"] and paused["sample"] > pos
        print("recorded",paused["sample"]-pos,"capture xruns",paused["capture_xruns"],flush=True)
        assert paused["capture_xruns"] == 0, paused
        if i == 1:
            target, = [name.strip() for name in sp.check_output(["pw-link", "-i"], text=True).splitlines()
                       if "Take 1/audio_in " in name]
            sp.run(["pw-link","-d", "synthetic-input:capture_MONO",target], check=True,timeout=8)
            deadline=time.monotonic()+8
            while True:
                time.sleep(.05)
                try:
                    c("transport.status", error="input_lost")
                    break
                except AssertionError as e:
                    if e.args[0]!=("transport.status", None, "input_lost") or time.monotonic()>deadline:
                        print("remaining links", [line for line in sp.check_output(["pw-link","-l"],text=True).splitlines() if "Take" in line],flush=True)
                        raise
            print("detected disconnect ms",round(1000*(time.monotonic()+8-deadline)),flush=True)
        start = time.monotonic()
        result = c("take.finish")
        assert result["transport"]["capture_xruns"] == 0
        assert not result["dirty"] and not result["transport"]["record_enabled"]
        assert tracks > 1 or ("   "+port) not in links()
        rows = c("session.regions")
        assert len(rows) == count+i+1
        old = {r["id"]: r for r in previous}
        row, = [r for r in rows if r["id"] not in old]
        assert all(r == old[r["id"]] for r in rows if r["id"] in old)
        assert row["start"] == pos and row["offset"] == q, (pos, row)
        previous = rows
        assert row["length"]>0 and row["start"]+row["length"] <= result["end"]
        assert row["length"] > 180*48000 if duration>180 and i==2 else row["length"] > 8000
        print("saved", row["length"], "at", pos, "xruns", paused["xruns"], "stop+read ms",
              round((time.monotonic()-start)*1000), flush=True)
    last = row["track_id"]
    c("mixer.mute", last, True)
    c("transport.auto_play", not original_auto)
    c("session.save")
    p.close()
    verifier = Peer(path, "--verify")
    assert sorted(rows,key=lambda a:a["id"]) == sorted(verifier.call("session.regions"),key=lambda a:a["id"])
    check = verifier.call("session.snapshot")
    assert check["transport"]["auto_play"] != original_auto
    assert next(t for t in check["tracks"] if t["id"] == last)["muted"]
    verifier.close()
    assert not (folder / ".dawlab-recording.json").exists()
    assert not list(folder.glob("*.pending")) and not list(folder.glob("*.reclog"))
    assert not any(n.get("value")!="0" for n in ET.parse(path).findall('.//Controllable[@name="rec-enable"]'))


def inside():
    assert Path(__file__)==Path("/live.py") and not Path("/dev/snd").exists()
    assert os.environ["XDG_RUNTIME_DIR"]=="/test/runtime" and os.environ["HOME"]=="/test/home"
    workers=[]
    try:
        for app in ("pipewire","wireplumber"):
            workers.append(sp.Popen([app],stderr=sp.DEVNULL))
            time.sleep(.65)
        sp.run(["pw-link","null-output:monitor_FL","synthetic-input:input_MONO"],check=True,timeout=4)
        settings = json.loads(os.environ["LAB_TEST"])
        if Path("/test/capture-commit-test").exists():
            import runpy
            runpy.run_path("/capture_commit.py")["exercise"](Peer, settings[0])
        else:
            capture(*settings)
    finally:
        for worker in reversed(workers):
            worker.terminate()
            worker.wait(timeout=4)


def pcm32(file):
    return sp.check_output(["ffmpeg","-v","error","-i",file,"-af","pan=mono|c0=c0","-f","f32le","-"])


def run():
    from test_overdub import CONFIG
    from test_dummy import pcm
    root = Path(__file__).resolve().parents[3]
    ap = argparse.ArgumentParser()
    ap.add_argument("--host",type=Path,required=True)
    ap.add_argument("--tree",type=Path,default=root)
    ap.add_argument("--studio-bin",type=Path,default=pcm.STUDIO_BIN)
    ap.add_argument("--quantum",type=int,default=512)
    ap.add_argument("--stress",action="store_true")
    ap.add_argument("--ace",action="store_true")
    ap.add_argument("--long",action="store_true")
    ap.add_argument("--series",action="store_true",help="24 short takes at one position with varying arm times")
    ap.add_argument("--commit", choices=("rearm", "seekroll", "fail", "fail-only", "fail-pending", "fail-restore", "fail-orphans", "series"),
                    help="exact punch boundaries, failed writes or recording workload in a private graph")
    ap.add_argument("--takes", type=int, default=100)
    ap.add_argument("--regions", type=int, default=10000)
    ap.add_argument("--csv", type=Path, help="new timings file for --commit series")
    a=ap.parse_args()
    if a.commit == "fail-orphans" and a.takes < 2:
        ap.error("fail-orphans requires both clean and dirty cases, use --takes 2 or more")
    if a.commit and (a.stress or a.ace or a.long or a.series or not 1 <= a.takes <= 250
                     or not 1 <= a.regions <= 15000 or a.quantum not in (128, 256, 512, 1024)):
        ap.error("use an isolated capture scenario with 1..250 takes and 1..15000 regions")
    if a.csv and (a.commit != "series" or a.csv.exists()):
        ap.error("use --csv with --commit series and a new path")
    if a.series and (a.stress or a.ace or a.long):
        ap.error("--series uses one dry track and short takes")
    settings=(a.quantum,200 if a.stress else 1,20 if a.stress else 1,a.ace,186 if a.long else .6,a.series)
    with tempfile.TemporaryDirectory() as tmp:
        work=Path(tmp)
        stage=work/"stage"
        stage.mkdir()
        (stage/"runtime").mkdir(mode=0o700)
        config=stage/"home/.config/pipewire/pipewire.conf.d"
        config.mkdir(parents=True)
        (config/"90-test.conf").write_text(two_sinks(CONFIG).replace("QUANTUM",str(a.quantum)))
        folder=pcm.seed_session(work,a.studio_bin.resolve(),pcm.reference_audio()["24"])
        if a.commit == "series":
            arrangement(folder, 1, 1, False)
            # Keep all old regions outside the synthetic recording interval.
            from importlib.util import module_from_spec, spec_from_file_location
            spec = spec_from_file_location("bench_stop", Path(__file__).resolve().parents[1]/"perf/bench_stop.py")
            bench = module_from_spec(spec)
            spec.loader.exec_module(bench)
            bench.make_fixture(folder, work/"series", a.regions)
            folder = work/"series"
        else:
            arrangement(folder,*settings[1:4])
        if a.commit:
            # Punch coordinates are samples here. BeatTime stores positions as
            # ticks and legitimately rounds off-grid boundaries.
            document = ET.parse(folder/"Base.ardour")
            document.find("Config/Option[@name='default-time-domain']").set("value", "AudioTime")
            document.write(folder/"Base.ardour", encoding="utf-8")
        shutil.copytree(folder,stage/"Base")
        args=["bwrap","--die-with-parent","--unshare-net","--unshare-pid","--clearenv"]
        for path in ("/usr","/bin","/lib","/lib64","/etc",str(a.tree.resolve()/"build"),str(a.tree.resolve()/"share")):
            if Path(path).exists():
                args.extend(["--ro-bind",path,path])
        if a.commit:
            (stage/"capture-commit-test").write_text(json.dumps([a.commit, a.takes, a.regions]))
            args += ["--ro-bind", Path(__file__).resolve().with_name("capture_commit.py"), "/capture_commit.py"]
            if a.commit.startswith("fail"):
                fault = work/"write-fault.so"
                if a.commit == "fail-orphans":
                    import runpy
                    script = Path(__file__).resolve().parents[1] / "experiments/orphan_tracks.py"
                    compile_shim = runpy.run_path(str(script))["compile_shim"]
                    compile_shim(a.tree.resolve(), Path(__file__).resolve().with_name("test_pending_failure.cc"), fault)
                    args += ["--ro-bind", script, "/orphan_tracks.py"]
                else:
                    fixture = "test_pending_failure.cc" if a.commit in ("fail-pending", "fail-restore") else "test_capture_failure.cc"
                    sp.run(["g++", "-std=c++17", "-shared", "-fPIC",
                            Path(__file__).resolve().with_name(fixture), "-o", fault, "-ldl"], check=True)
                args += ["--ro-bind", fault, "/write-fault.so"]
        sp.run(args+["--dev","/dev","--proc","/proc","--tmpfs","/tmp","--tmpfs","/run",
                     "--bind",stage,"/test","--ro-bind",a.host.resolve().parent,"/host",
                     "--ro-bind",Path(__file__).resolve(),"/live.py","--setenv","XDG_RUNTIME_DIR","/test/runtime",
                     "--setenv","HOME","/test/home","--setenv","PATH","/usr/bin:/bin","--setenv","LANG","C.UTF-8",
                     "--setenv","LAB_TEST",json.dumps(settings),"--chdir","/test",
                     "dbus-run-session","--","python3","-IB","/live.py","--private"],check=True,timeout=90+settings[4]+(a.takes*15 if a.commit == "series" else a.takes if a.commit == "fail-orphans" else 0))
        if a.commit:
            if a.csv:
                with a.csv.open("xb") as dest:
                    dest.write((stage/"timings.csv").read_bytes())
            return
        session=stage/"Base"
        files=session/"interchange/Base/audiofiles"
        raw=pcm32(files/"Take-1.wav")
        reference=pcm32(files/"Signal.wav")
        if a.series:
            waves = list(files.glob("Take*.wav"))
            assert len(waves) == 24
            for f in waves:
                body = pcm32(f)[4*(a.quantum+1024):-4*1024]
                offset = 4*(12502+1024)
                assert body and body == reference[offset:offset+len(body)], f
            print("PASS inner Float32 samples of all 24 takes match the reference")
        else:
            first=raw[4*(a.quantum+2048):4*(a.quantum+8048)]
            expected=reference[4*(12001+2048):4*(12001+8048)]
            assert len(first)==24000 and any(first)
            if not a.stress:
                assert (first==expected) != a.ace
        out=work/"stock.wav"
        pcm.run(work/"stock",Path("/usr/bin/ardour9-export"),"-s","48000","-b","float","-o",out,session,"Base")
        end=max(sum(int(n[1:]) for n in r.get("length").split("@"))//5880
                for r in ET.parse(session/"Base.ardour").findall("Playlists/Playlist/Region"))
        with out.open("rb") as f:
            hdr=f.read(4096)
        frames=struct.unpack_from("<I",hdr,hdr.index(b"data")+4)[0]//8
        assert end<=frames<end+20
        print("stock export",frames,"end",end,"ACE",a.ace,"quantum",a.quantum)

if __name__=="__main__":
    inside() if sys.argv[1:]==["--private"] else run()
