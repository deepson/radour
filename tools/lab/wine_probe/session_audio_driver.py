# SPDX-License-Identifier: GPL-3.0-or-later
"""Fixed child of session_audio.py. All writable files are on private tmpfs."""
import json
import os
from contextlib import ExitStack
from pathlib import Path
import runpy
import shutil
import struct
import subprocess
import sys
import time
import wave
from xml.etree import ElementTree as ET

ROOT = Path("/profile/test")
SESSION = ROOT / "Dub"
LUA = "/studio/bin/ardour9-lua"
EXPORT = "/studio/bin/dawlab9-export"
PRESET = "873b5a40-a3a6-42bb-af9b-0b2ee505638c"
BRIDGE = "/studio/runtime/yabridge/libyabridge-vst2.so"
HOST_IMAGE = b" /studio/runtime/yabridge/yabridge-host.exe.so"


def dual_inputs(xml, audio):
    """Split the original PCM24 into disjoint stereo tracks. Keep unity routing."""
    with wave.open(str(audio), "rb") as wav:
        params = wav.getparams()
        raw = wav.readframes(params.nframes)
    tasks = []
    master = xml.findall('Routes/Route[@name="Master"]/IO[@direction="Input"]/Port')
    assert [port.get("name") for port in master] == ["Master/audio_in 1", "Master/audio_in 2"]
    expected = {p: set() for p in master}
    for channel, name in enumerate(("Anna", "Boris")):
        path = audio.with_name(name + ".wav")
        tracks = bytearray(len(raw))
        for i in range(3 * channel, 3 * channel + 3):
            tracks[i::6] = raw[i::6]
        with wave.open(str(path), "wb") as wav:
            wav.setparams(params)
            wav.writeframes(tracks)
        route, = xml.findall(f'Routes/Route[@name="{name}"]')
        playlist, = xml.findall(f'Playlists/Playlist[@id="{route.attrib["audio-playlist"]}"]')
        assert playlist.get("orig-track-id") == route.get("id")
        tasks.append((playlist, path))
        ports = route.findall('IO[@direction="Output"]/Port')
        assert [p.get("name") for p in ports] == [f"{name}/audio_out {i}" for i in (1, 2)]
        for src, dst in zip(ports, master):
            expected[src] = {dst.get("name")}
            expected[dst].add(src.get("name"))
    assert tasks[0][0] is not tasks[1][0]
    for port, peers in expected.items():
        existing = [c.get("other") for c in port.findall("Connection")]
        assert port.get("type") == "audio" and not port.findall("ExtConnection[@other]")
        assert len(set(existing)) == len(existing) and set(existing) <= peers
        for other in sorted(peers.difference(existing)):
            ET.SubElement(port, "Connection", other=other)
    return tasks


def seed(multi=False):
    # Declare only media, length, disabled fades and the synthetic stereo route.
    # The plugin, gain, bypass and both snapshots are created by Ardour itself.
    audio = SESSION / "interchange/Dub/audiofiles/Signal.wav"
    shutil.copyfile("/probe/input.wav", audio)
    with wave.open(str(audio), "rb") as wav:
        assert wav.getparams()[:4] == (2, 3, 48000, 96037)
    path = SESSION / "Dub.ardour"
    xml = ET.parse(path)
    root = xml.getroot()
    if multi:
        tasks = dual_inputs(xml, audio)
    else:
        wire = runpy.run_path("/probe/wire.py")["wire_pcm_master"]
        wire(xml)
        assert not wire(xml)
        tasks = [(xml.find("Playlists/Playlist"), audio)]
    counter = int(root.get("id-counter"))

    def new_id():
        nonlocal counter
        counter += 1
        return str(counter)

    root.set("session-range-is-free", "0")
    for option in ("use-region-fades", "use-transport-fades", "use-monitor-fades"):
        xml.find(f'Config/Option[@name="{option}"]').set("value", "0")
    ticks = int(xml.find("TempoMap").get("superclocks-per-second"))
    assert ticks % 48000 == 0
    end = f"a{96037 * ticks // 48000}"
    assert len(xml.findall("Playlists/Playlist")) == len(tasks)
    for playlist, source in tasks:
        region = dict(name=source.stem, type="audio", channels="2", start="a0", length=f"{end}@a0",
                      opaque="1", muted="0")
        region.update({"fade-in-active": "0", "fade-out-active": "0", "scale-amplitude": "1"})
        for channel in range(2):
            source_id = new_id()
            ET.SubElement(xml.find("Sources"), "Source", name=source.name, type="audio",
                          channel=str(channel), id=source_id, flags="CanRename", origin="", gain="1")
            region[f"source-{channel}"] = region[f"master-source-{channel}"] = source_id
        ET.SubElement(xml.find("Regions"), "Region", region, id=new_id()).set("whole-file", "1")
        ET.SubElement(playlist, "Region", region, id=new_id()).set("whole-file", "0")
    assert not xml.findall("Locations/Location[@flags='IsSessionRange']")
    ET.SubElement(xml.find("Locations"), "Location", id=new_id(), name="session",
                  start="a0", end=end, flags="IsSessionRange", locked="0")
    root.set("id-counter", str(counter))
    xml.write(path, encoding="utf-8", xml_declaration=True)

    preset = ET.Element("ExportPreset", id=PRESET, name="Gain PCM")
    ET.SubElement(preset, "ExportFormat", id="20b4ab09-6452-4cb3-bd66-b921cdbd2942")
    filename = ET.SubElement(preset, "ExportFilename")
    ET.SubElement(filename, "Folder", relative="1", path="export")
    for field in ("label", "session", "snapshot", "timespan", "revision", "time", "date"):
        ET.SubElement(filename, "Field", name=field, enabled="1" if field == "timespan" else "0")
    ET.ElementTree(preset).write(ROOT / "preset/gain.preset", encoding="utf-8", xml_declaration=True)


def empty_playlist(multi=False):
    # Keep active processors and session range. Remove only playable regions.
    xml = ET.parse(SESSION / "Dub.ardour")
    playlists = xml.findall("Playlists/Playlist")
    assert len(playlists) == (2 if multi else 1)
    for playlist in playlists:
        region, = playlist.findall("Region")
        playlist.remove(region)
    xml.write(SESSION / "Empty.ardour", encoding="utf-8", xml_declaration=True)


def plugin_path(host, env):
    if host == "native":
        assert env["LXVST_PATH"] == "/probe/native" and not env.get("DAWLAB_WINDOWS_VST2")
        return "/probe/native/Gain.so"
    # Prefer the per-profile overlay, including when LXVST_PATH remains /empty.
    # Older session_probe versions supplied the same folder via LXVST_PATH.
    path = env.get("DAWLAB_WINDOWS_VST2") or env["LXVST_PATH"]
    scan = json.loads(Path("/tmp/sync.json").read_bytes())["scan"]["vst2"]
    assert path == scan and path.startswith("/profile/") and ":" not in path
    return path + "/Gain.so"


def host_processes(proc):
    """Count processes mapping the bundled host, never its threads or services."""
    pids = []
    for entry in proc.iterdir():
        if not entry.name.isdecimal():
            continue
        try:
            with (entry / "maps").open("rb") as mappings:
                if any(line.rstrip().endswith(HOST_IMAGE) for line in mappings):
                    pids.append(int(entry.name))
        except (FileNotFoundError, ProcessLookupError):
            continue
    return sorted(pids)


def shared_identity(proc):
    # A group can outlive its first client. Linux stat field 22 distinguishes
    # a continuing process from a different host that acquired the same PID.
    pid, = host_processes(proc)
    line = (proc / str(pid) / "stat").read_bytes()
    fields = line.rsplit(b") ", 1)[1].split()
    started = int(fields[19])
    assert int(line.split(b" ", 1)[0]) == pid and started > 0
    return pid, started


def run(phase, cmd, host, group=None):
    print("AUDIO_BEGIN|" + phase, file=sys.stderr, flush=True)
    # Observe the actual exporter, including the silent and bypassed cases.
    # The PID belongs to this child. The CLI shell scripts exec the engine.
    wrapper = plugin_path(host, os.environ)
    required = {wrapper, BRIDGE} if host == "yabridge" else {wrapper}
    observed = False
    gate = group and phase in ("create", "reopen", "bypass")
    watch_export = group == "shared" and cmd[0] == EXPORT
    ready = ROOT / ("ready-" + phase)
    captured = False
    with ExitStack() as stack:
        # The CLI flushes "* Writing" after loading the snapshot and before
        # starting export. Wine and yabridge diagnostics remain on stderr.
        output = stack.enter_context((ROOT / (phase + ".log")).open("xb+")) if watch_export else sys.stderr
        child = stack.enter_context(subprocess.Popen(cmd, stdin=subprocess.PIPE if gate else subprocess.DEVNULL,
                                                     stdout=output))
        try:
            deadline = time.monotonic() + 90
            while child.poll() is None:
                if time.monotonic() >= deadline:
                    raise TimeoutError(phase)
                try:
                    maps = Path(f"/proc/{child.pid}/maps").read_text()
                except (FileNotFoundError, ProcessLookupError):
                    break
                paths = {line.split(None, 5)[-1] for line in maps.splitlines() if " r-xp " in line}
                if host == "native":
                    assert not any("yabridge" in name.lower() for name in paths)
                if required <= paths:
                    observed = True
                if watch_export and not captured and b"* Writing " in os.pread(output.fileno(), 4096, 0):
                    if required <= paths:
                        pid, started = shared_identity(Path("/proc"))
                        print(f"DUO_SHARED|{phase}|{pid}|{started}", file=sys.stderr, flush=True)
                        captured = True
                if gate and not captured and ready.is_file() and ready.read_bytes() == b"ready\n":
                    assert required <= paths, f"missing active modules {required}"
                    hosts = host_processes(Path("/proc"))
                    print(f"DUO_HOSTS|{phase}|" + ",".join(map(str, hosts)), file=sys.stderr, flush=True)
                    assert len(hosts) == {"native": 0, "isolated": 2, "shared": 1}[group]
                    if group == "shared":
                        pid, started = shared_identity(Path("/proc"))
                        assert hosts == [pid]
                        print(f"DUO_SHARED|{phase}|{pid}|{started}", file=sys.stderr, flush=True)
                    child.stdin.write(b"captured\n")
                    child.stdin.flush()
                    captured = True
                try:
                    child.wait(timeout=0.01)
                except subprocess.TimeoutExpired:
                    pass
            assert child.wait(timeout=5) == 0, phase
        finally:
            if child.poll() is None:
                child.kill()
            if watch_export:
                output.seek(0)
                shutil.copyfileobj(output, sys.stderr.buffer)
                sys.stderr.buffer.flush()
    assert phase == "seed" or observed, f"{phase} never mapped {required}"
    assert not (gate or watch_export) or captured, f"missing process snapshot for {phase}"
    if observed:
        print("AUDIO_MAP|" + phase + "|" + wrapper, file=sys.stderr, flush=True)
    print("AUDIO_END|" + phase, file=sys.stderr, flush=True)


def main():
    host = os.environ.get("AUDIO_PROBE_HOST")
    if (not __debug__ or host not in ("yabridge", "native") or os.environ.get("LAB_PROBE") != "sandbox"
            or os.environ.get("HOME") != "/profile" or Path.cwd() != Path("/probe")):
        raise RuntimeError("session_audio.py sandbox required")
    group = os.environ.get("AUDIO_PROBE_GROUP")
    if group:
        assert (host, group) in (("native", "native"), ("yabridge", "isolated"), ("yabridge", "shared"))
        if host == "yabridge":
            wrapper = Path(plugin_path(host, os.environ))
            assert wrapper.resolve(strict=True) == wrapper
            # Only the private writable profile, after sync and launcher checks.
            with wrapper.with_name("yabridge.toml").open("x") as f:
                f.write('["Gain.so"]\n')
                if group == "shared":
                    f.write('group = "lab-gain-probe"\n')
    (ROOT / "preset").mkdir()
    for phase in ("seed", "create", "reopen", "bypass"):
        run(phase, [LUA, "--", "/probe/session_audio.lua", phase, "96037", PRESET], host, group)
        if phase == "seed":
            seed(bool(group))
    empty_playlist(bool(group))
    for case, snapshot in (("restored", "Dub"), ("repeat", "Dub"), ("bypass-pcm", "Bypass"), ("empty", "Empty")):
        path = ROOT / (case + ".wav")
        assert not path.exists()
        run(case, [EXPORT, "-s", "48000", "-b", "float", "-o", str(path), str(SESSION), snapshot], host, group)
    # Fixed binary frames only. No host directory is writable from inside bwrap.
    for name in ("live", "restored", "repeat", "bypass-pcm", "empty"):
        blob = (ROOT / (name + ".wav")).read_bytes()
        sys.stdout.buffer.write(struct.pack("<I", len(blob)) + blob)


if __name__ == "__main__":
    main()
