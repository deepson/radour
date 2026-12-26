# SPDX-License-Identifier: GPL-3.0-or-later
"""Run the optional D6 bridge through an existing Linux libardour build."""
import argparse
import hashlib
import os
from pathlib import Path
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import wave
import xml.etree.ElementTree as ET

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
from test_pcm import FRAMES, RATE, reference_audio

URI = "urn:dawlab:bridge-gain"
RANGES = [(0, FRAMES), (255, 510), (256, 512), (257, 514), (1023, 2048)]


def prepare(root, work, nodes):
    build = root / "build"
    for name in ("lib", "dummy", "pan", "empty", "lv2"):
        (work / name).mkdir()
    # Copy only Waf binaries, never run installation wrappers or modify build/.
    for pattern in ("*/lib*.so", "ctrl-interface/*/lib*.so", "tk/suil/libsuil.so"):
        for lib in (build / "libs").glob(pattern):
            info = subprocess.check_output(["readelf", "-d", lib], text=True,
                                           env={"PATH": os.environ["PATH"], "LC_ALL": "C"})
            soname = re.search(r"SONAME.*?\[([^]]+)\]", info)
            name = soname[1] if soname else lib.name
            if Path(name).name != name:
                raise ValueError(f"Unexpected SONAME {name}")
            shutil.copyfile(lib, work / "lib" / name)
    shutil.copy(build / "libs/backends/dummy/libdummy_audiobackend.so", work / "dummy")
    for panner in (build / "libs/panners").glob("*/lib*.so"):
        shutil.copy(panner, work / "pan")
    shutil.copy(build / "luasession/luasession", work / "lua")
    shutil.copy(build / "session_utils/dawlab9-export", work / "export")
    shutil.copyfile(HERE / "export.lua", work / "export.lua")
    bundle = work / "lv2" / "gain.lv2"
    options = ["--groups"] if nodes > 1 else []
    subprocess.run([sys.executable, "-B", HERE / "check.py", *options, "--build-only", bundle], check=True)
    return bundle


def run(work, label, *args):
    profile = work / "profiles" / label
    profile.mkdir(mode=0o700, parents=True)
    env = dict(PATH="/usr/bin:/bin", LC_ALL="C", TZ="UTC", LD_LIBRARY_PATH="/case/lib",
               ARDOUR_BACKEND_PATH="/case/dummy", ARDOUR_PANNER_PATH="/case/pan",
               ARDOUR_NO_PATCHFILES="1", LV2_PATH="/case/lv2", TMPDIR="/tmp")
    for var in ("HOME", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME",
                "XDG_STATE_HOME", "XDG_RUNTIME_DIR"):
        env[var] = "/case/profiles/" + label
    for var in ("ARDOUR_CONFIG_PATH", "ARDOUR_DATA_PATH", "ARDOUR_DLL_PATH", "LADSPA_PATH",
                "LADSPA_RDF_PATH", "LXVST_PATH", "VST_PATH", "VST3_PATH", "VAMP_PATH"):
        env[var] = "/case/empty"

    # No host home, session trees, physical devices or network. A separate
    # network namespace also avoids having to bring up a loopback interface.
    cmd = ["unshare", "--user", "--map-root-user", "--net", "bwrap", "--unshare-pid",
           "--unshare-ipc", "--die-with-parent", "--clearenv", "--ro-bind", "/usr/lib", "/usr/lib",
           "--symlink", "usr/lib", "/lib", "--symlink", "usr/lib", "/lib64",
           "--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp",
           "--bind", work, "/case", "--chdir", "/case"]
    # LADSPA and VST3 have additional hardcoded search directories.
    for name in ("ladspa", "vst3", "vst", "lv2", "lxvst", "linux_vst"):
        path = Path("/usr/lib") / name
        if path.exists():
            cmd.extend(["--ro-bind", work / "empty", path])
    for key, value in env.items():
        cmd.extend(["--setenv", key, value])
    result = subprocess.run([*cmd, *args], stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                            cwd=work, timeout=30)
    (work / (label + ".log")).write_bytes(result.stdout)
    log = result.stdout.decode(errors="replace")
    if result.returncode:
        raise RuntimeError(f"{label} exited with {result.returncode}\n{log}")
    return log


def lua(work, action, nodes):
    log = run(work, action, "/case/lua", "/case/export.lua", action, str(nodes))
    if f"D6 saved {action}" not in log:
        raise RuntimeError(log)
    if action != "create":
        report = re.search(rf"D6 Dummy {action} (\d+) (\d+) 1024 0 2\b", log)
        if not report:
            raise RuntimeError(log)
        print(report[0], flush=True)
        return int(report[2])


def attach(work, source):
    session = work / "Voice"
    path = session / "Voice.ardour"
    wav = session / "interchange/Voice/audiofiles/test.wav"
    with wave.open(str(wav), "wb") as stream:
        stream.setparams((2, 3, RATE, FRAMES, "NONE", "not compressed"))
        stream.writeframes(source)
    xml = ET.parse(path)
    root = xml.getroot()
    ids = iter(range(int(root.get("id-counter")) + 1, 2**63))
    root.set("session-range-is-free", "0")
    # Locations follow the session domain. BeatTime rounds short sample
    # ranges to ticks before the exporter sees them (even without an LV2).
    xml.find('Config/Option[@name="default-time-domain"]').set("value", "AudioTime")
    for key in ("region", "transport", "monitor"):
        xml.find(f'Config/Option[@name="use-{key}-fades"]').set("value", "0")
    ticks = int(xml.find("TempoMap").get("superclocks-per-second")) // RATE
    end = f"a{FRAMES * ticks}"
    region = dict(name="Signal", type="audio", channels="2", start="a0", length=f"{end}@a0",
                  opaque="1", muted="0")
    region.update({"fade-in-active": "0", "fade-out-active": "0", "scale-amplitude": "1"})
    for c in range(2):
        sid = str(next(ids))
        ET.SubElement(xml.find("Sources"), "Source", name=wav.name, type="audio",
                      channel=str(c), id=sid, flags="CanRename", origin="", gain="1")
        region[f"source-{c}"] = region[f"master-source-{c}"] = sid
    ET.SubElement(xml.find("Regions"), "Region", region, id=str(next(ids))).set("whole-file", "1")
    for name in ("Voice FX", "Anchor"):
        pid = xml.find(f'Routes/Route[@name="{name}"]').get("audio-playlist")
        pl = xml.find(f'Playlists/Playlist[@id="{pid}"]')
        ET.SubElement(pl, "Region", region, id=str(next(ids))).set("whole-file", "0")
    ET.SubElement(xml.find("Locations"), "Location", id=str(next(ids)), name="session",
                  start="a0", end=end, flags="IsSessionRange", locked="0")
    root.set("id-counter", str(next(ids)))
    xml.write(path, encoding="utf-8", xml_declaration=True)
    return path, ticks, wav


def check_state(path, bridge, nodes):
    xml = ET.parse(path)
    for name in ("Voice FX", "Anchor", "Master"):
        track = xml.find(f'Routes/Route[@name="{name}"]')
        amp = track.find('Processor[@type="amp"]/Controllable[@name="gaincontrol"]')
        if float(amp.get("value")) != (1 if name == "Voice FX" and bridge else 0.5):
            raise RuntimeError(f"Unexpected fader on {name}")
    plugins = xml.findall('Routes/Route/Processor[@type="lv2"]')
    if len(plugins) != int(bridge):
        raise RuntimeError("Unexpected plugin count")
    if bridge:
        p = plugins[0]
        if p is not xml.find('Routes/Route[@name="Voice FX"]/Processor[@type="lv2"]'):
            raise RuntimeError("Bridge on the wrong route")
        uri = f"{URI}-{nodes}" if nodes > 1 else URI
        if (p.get("unique-id"), p.get("active"), p.get("count")) != (uri, "1", "2"):
            raise RuntimeError("Not a stereo bridge")
        controls = {port.get("symbol"): float(port.get("value")) for port in p.findall("lv2/Port")}
        gains = [0.5] if nodes == 1 else [0.125, 4, 2, 0.5, 0.25, 4, 0.5, 2]
        expected = {"gain": gains[0], "freewheel": 0, "restart": 0}
        expected.update({f"gain_{n}": gains[n - 1] for n in range(2, nodes + 1)})
        if controls != expected:
            raise RuntimeError(f"Bad saved controls {controls}")


def pcm(path, frames):
    raw = path.read_bytes()
    if struct.unpack_from("<4sI4s", raw) != (b"RIFF", len(raw) - 8, b"WAVE"):
        raise ValueError(f"{path} invalid RIFF")
    pos, chunks = 12, {}
    while pos < len(raw):
        name, size = struct.unpack_from("<4sI", raw, pos)
        pos += 8
        if pos + size > len(raw) or name in chunks:
            raise ValueError(f"{path} invalid chunk {name}")
        chunks[name] = raw[pos:pos + size]
        pos += size + size % 2
    fmt = struct.unpack_from("<HHIIHH", chunks[b"fmt "])
    if fmt != (3, 2, RATE, RATE * 8, 8, 32) or len(chunks[b"data"]) != frames * 8:
        raise ValueError(f"{path} unexpected WAV {fmt}, {len(chunks[b'data'])} bytes")
    return chunks[b"data"]


def render(work, path, ticks, label, extent, expected):
    start, end = extent
    snapshot = path.stem
    if extent != (0, FRAMES):
        # Only sub-ranges need new snapshots. Full bridge renders use
        # exactly the file written by Session::save_state().
        xml = ET.parse(path)
        location = xml.find('Locations/Location[@flags="IsSessionRange"]')
        location.set("start", f"a{start * ticks}")
        location.set("end", f"a{end * ticks}")
        snapshot = label
        xml.write(path.with_name(snapshot + ".ardour"), encoding="utf-8", xml_declaration=True)
    log = run(work, label, "/case/export", "-s", str(RATE), "-b", "float", "-o",
              f"/case/{label}.wav", "/case/Voice", snapshot)
    actual = pcm(work / (label + ".wav"), end - start)
    if actual != expected:
        frame = next(i for i, (a, b) in enumerate(zip(actual, expected)) if a != b) // 8
        raise RuntimeError(f"{label} frame {frame + start} expected "
                           f"{struct.unpack_from('<ff', expected, frame * 8)}, got "
                           f"{struct.unpack_from('<ff', actual, frame * 8)}\n{log}")
    print(f"PASS {label} [{start}, {end}) {hashlib.sha256(actual).hexdigest()}", flush=True)
    return actual, log


def check(root, work, nodes):
    bundle = prepare(root, work, nodes)
    extents = RANGES[:1] if nodes > 1 else RANGES
    lib, = (work / "lib").glob("libardour.so*")
    print(f"{lib.name} SHA-256 {hashlib.sha256(lib.read_bytes()).hexdigest()}", flush=True)
    lua(work, "create", nodes)
    reference = reference_audio()
    path, ticks, wav = attach(work, reference["24"])
    original = wav.read_bytes()
    check_state(path, False, nodes)
    baseline = {}
    for start, end in extents:
        baseline[start], _ = render(work, path, ticks, f"plain-{start}", (start, end),
                                    reference["float"][start * 8:end * 8])
    preroll = lua(work, "insert", nodes)
    check_state(path, True, nodes)
    render(work, path, ticks, "bridge", RANGES[0], baseline[0])
    if lua(work, "reopen", nodes) != preroll:
        raise RuntimeError("Latency preroll changed after reload")
    check_state(path, True, nodes)
    for extent in extents:
        render(work, path, ticks, f"reloaded-{extent[0]}", extent, baseline[extent[0]])
    if nodes > 1:
        if original != wav.read_bytes():
            raise RuntimeError("Source WAV changed")
        print(f"PASS {nodes} gain controls on both channels after reload, source unchanged")
        return
    # A missing worker must expose the delayed dry path. With the anchor
    # still at 0.5 and master at 0.5 the sum must be 0.75 of the source.
    dry = b"".join(struct.pack("<f", x * 1.5) for x, in struct.iter_unpack("<f", baseline[0]))
    worker = bundle / "bridge-host"
    hidden = worker.rename(work / "hidden-host")
    try:
        render(work, path, ticks, "fallback", RANGES[0], dry)
    finally:
        hidden.rename(worker)

    # Make the bridge's freewheeling input observable on a separate render.
    subprocess.run([os.environ.get("CXX", "c++"), "-std=c++17", "-Wall", "-Wextra", "-O2",
                    "-fPIC", "-shared", "-Wl,-z,defs", HERE / "export_probe.cc",
                    "-o", bundle / "probe.so", "-ldl"], check=True, cwd=work,
                   env=dict(PATH=os.environ["PATH"], HOME=work, TMPDIR=work, LC_ALL="C"))
    manifest = bundle / "manifest.ttl"
    previous = manifest.read_bytes()
    try:
        manifest.write_bytes(previous.replace(b"<bridge.so>", b"<probe.so>"))
        _, log = render(work, path, ticks, "observed", RANGES[0], baseline[0])
    finally:
        manifest.write_bytes(previous)
    reports = re.findall(r"D6 probe live=(\d+) offline=(\d+) frames=(\d+) signal=(\d+) errors=(\d+) misses=(\d+)", log)
    if len(reports) != 2:
        raise RuntimeError(log)
    for report in reports:
        live, offline, frames, signal, errors, misses = map(int, report)
        if not live or not offline or frames < FRAMES or signal != FRAMES or errors or misses:
            raise RuntimeError(log)
        print(f"PASS probe live={live} offline={offline} frames={frames} signal={signal} "
              f"errors={errors} misses={misses}")
    if original != wav.read_bytes():
        raise RuntimeError("Source WAV changed")
    print("PASS original PCM24 WAV unchanged")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=HERE.parents[2], help="source root with a built build/")
    parser.add_argument("--group-recall", type=int, choices=(2, 4, 8), default=1,
                        help="only run full renders before/after group insertion and session reload")
    parser.add_argument("--keep-under", type=Path, help="retain the new test directory under this parent")
    args = parser.parse_args()
    if args.keep_under:
        check(args.root.resolve(), Path(tempfile.mkdtemp(prefix="d6-", dir=args.keep_under)).resolve(), args.group_recall)
    else:
        with tempfile.TemporaryDirectory(prefix="d6-") as workdir:
            check(args.root.resolve(), Path(workdir).resolve(), args.group_recall)
