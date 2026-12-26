#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Record, undo, reopen and record again. Linux, local build, no existing sessions."""

import argparse
import ast
import hashlib
import math
import os
from pathlib import Path
import resource
import shutil
import struct
import subprocess
import tempfile
import xml.etree.ElementTree as ET

HERE = Path(__file__).resolve().parent
PUNCHES = [(12013, 24516)] * 2 + [(42019, 54728)] * 2
DELAY_TTL = """@prefix lv2: <http://lv2plug.in/ns/lv2core#> .
@prefix doap: <http://usefulinc.com/ns/doap#> .
<urn:dawlab:routing-delay> a lv2:Plugin ;
    doap:name "DAW Lab recording probe" ;
    lv2:binary <delay.so> ;
    lv2:port
        [ a lv2:InputPort, lv2:AudioPort ; lv2:index 0 ; lv2:symbol "in" ; lv2:name "Input" ],
        [ a lv2:OutputPort, lv2:AudioPort ; lv2:index 1 ; lv2:symbol "out" ; lv2:name "Output" ],
        [ a lv2:OutputPort, lv2:ControlPort ; lv2:index 2 ; lv2:symbol "latency" ; lv2:name "Latency" ;
          lv2:designation lv2:latency ; lv2:portProperty lv2:reportsLatency, lv2:integer ;
          lv2:minimum 0 ; lv2:maximum 37 ] .
"""


def build(root, work, *, edges=False, cold=False, tail=False):
    # Only read the configured tree. Keep the same libardour throughout all restarts,
    # even when the installed Studio prefix is one incremental build behind.
    cache = {}
    for line in (root / "build/c4che/_cache.py").read_text().splitlines():
        key, _, value = line.partition(" = ")
        if key in ("CXX", "CXXFLAGS", "DEFINES", "PREFIX") or key.startswith("INCLUDES_"):
            cache[key] = ast.literal_eval(value)
    prefix = Path(cache["PREFIX"])
    lib = prefix / "lib/ardour9"
    shutil.copyfile(root / "build/libs/ardour/libardour.so.3", work / "libardour.so.3")
    cpp = work / "native.cc"
    shutil.copyfile(HERE / "record_guard.cc", cpp)
    flags = cache["CXX"] + cache["CXXFLAGS"] + ["-Wno-deprecated-declarations", '-DPACKAGE="libardour"']
    if edges or cold or tail:
        # Only the standalone observer reads the engine's private callback state.
        shutil.copyfile(HERE / "record_guard_edges.h", work / "record_guard_edges.h")
        flags += ["-DRECORD_GUARD_EDGES", "-fno-access-control"]
    if tail:
        shutil.copyfile(HERE / "record_guard_tail.h", work / "record_guard_tail.h")
        flags += ["-DRECORD_GUARD_TAIL"]
    if cold:
        shutil.copyfile(HERE / "record_guard_cold.h", work / "record_guard_cold.h")
        flags += ["-DRECORD_GUARD_COLD"]
    flags += ["-D" + d for d in cache["DEFINES"]]
    inc = ["libs/ctrl-interface/control_protocol", "session_utils", "libs",
           "build/libs", "libs/ardour", "build/libs/ardour", "libs/pbd", "build/libs/pbd"]
    for folder in ("libs", "libs/tk"):
        inc.extend(str(p.relative_to(root)) for p in (root / folder).iterdir() if p.is_dir())
    for key, value in cache.items():
        if key.startswith("INCLUDES_"):
            inc.extend(value)
    flags += ["-I" + str(root / p) for p in dict.fromkeys(inc)]
    libs = ["-L" + str(lib), "-Wl,-rpath-link," + str(lib), "-lpbd", "-levoral", "-ltemporal", "-lmidipp"]
    libs += subprocess.check_output(["pkg-config", "--libs", "glibmm-2.4", "giomm-2.4", "libxml-2.0"],
                                    text=True).split()
    native = [cpp, root / "build/session_utils/common.cc.1.o", work / "libardour.so.3"]
    env = dict(os.environ, TMPDIR=str(work))
    subprocess.run(flags + native + libs + ["-o", work / "native"], cwd=work, env=env, check=True)
    delay = work / "delay.lv2"
    delay.mkdir()
    (delay / "manifest.ttl").write_text(DELAY_TTL)
    subprocess.run(["cc", "-shared", "-fPIC", root / "tools/lab/test_routing_ref_delay.c",
                    "-o", delay / "delay.so"], cwd=work, env=env, check=True)
    return prefix


def run_stage(work, prefix, case, block, stage, *, expected_errors=()):
    profile = case / f"profile-{stage}"
    profile.mkdir()
    lib = prefix / "lib/ardour9"
    inside = Path("/studio/lib/ardour9")
    command = ["bwrap", "--unshare-net", "--unshare-pid", "--die-with-parent", "--new-session",
               "--clearenv", "--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp", "--tmpfs", "/run"]
    for location in ("/usr", "/etc", "/bin", "/lib", "/lib64"):
        if Path(location).exists():
            command += ["--ro-bind", location, location]
    command += ["--ro-bind", prefix, "/studio", "--tmpfs", inside / "backends", "--tmpfs", inside / "LV2"]
    for rel in ("backends/libdummy_audiobackend.so", "LV2/a-comp.lv2", "LV2/reasonablesynth.lv2"):
        command += ["--ro-bind", lib / rel, inside / rel]
    command += ["--ro-bind", work / "libardour.so.3", "/engine/libardour.so.3",
                "--ro-bind", work / "delay.lv2", inside / "LV2/delay.lv2",
                "--ro-bind", work / "native", "/probe", "--bind", case, "/job", "--chdir", "/job"]
    env = {"PATH": "/usr/bin:/bin", "LC_ALL": "C", "TZ": "UTC", "LD_LIBRARY_PATH": f"/engine:{inside}",
           "ARDOUR_DLL_PATH": inside, "ARDOUR_BACKEND_PATH": inside / "backends", "ARDOUR_NO_PATCHFILES": "1",
           "ARDOUR_CONFIG_PATH": "/studio/etc/ardour9", "ARDOUR_DATA_PATH": "/studio/share/ardour9",
           "LV2_PATH": inside / "LV2"}
    for key in ("HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_DATA_HOME", "XDG_STATE_HOME",
                "XDG_RUNTIME_DIR", "TMPDIR", "LADSPA_PATH", "LXVST_PATH", "VST_PATH", "VST3_PATH"):
        (profile / key).mkdir(mode=0o700)
        env[key] = Path("/job") / profile.name / key
    for key, value in env.items():
        command += ["--setenv", key, value]
    command += ["--", "/probe", str(block), str(stage)]
    log = profile / "log.txt"
    with log.open("w") as stream:
        result = subprocess.run(command, timeout=35, stdout=stream, stderr=subprocess.STDOUT)
    output = log.read_text()
    print(output, end="", flush=True)
    errors = tuple(line.split("[ERROR]: ")[-1] for line in output.splitlines() if "[ERROR]" in line)
    if (result.returncode or output.splitlines().count(f"PASS {stage}") != 1
            or output.count("[ERROR]") != len(expected_errors) or errors != expected_errors or "[FATAL]" in output):
        raise RuntimeError(f"Failed {block=} {stage=} exit={result.returncode} log={log}")
    return output.splitlines()


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def wave_data(blob, frames):
    """Check the file itself, including the last partial period and RIFF sizes."""
    require(blob[:4] == b"RIFF" and blob[8:12] == b"WAVE" and
            struct.unpack_from("<I", blob, 4)[0] + 8 == len(blob), "RIFF size")
    pos, chunks = 12, {}
    while pos < len(blob):
        require(pos + 8 <= len(blob), "short chunk")
        name, size = struct.unpack_from("<4sI", blob, pos)
        pos += 8
        require(name not in chunks and pos + size <= len(blob), "bad chunk")
        chunks[name] = blob[pos:pos + size]
        pos += size + (size & 1)
    fmt = chunks[b"fmt "]
    require(pos == len(blob) and struct.unpack_from("<HHIIHH", fmt) == (65534, 1, 48000, 192000, 4, 32)
            and fmt[16:20] == struct.pack("<HH", 22, 32)
            and fmt[24:] == bytes.fromhex("0300000000001000800000aa00389b71"), "mono float32 format")
    data = chunks[b"data"]
    require(len(data) == frames * 4 and chunks[b"fact"] == struct.pack("<I", frames), "frame count")
    return data


def wave(blob, frames, channel, phase):
    data = wave_data(blob, frames)
    require(hashlib.sha256(data[:48 * 4]).hexdigest() == phase, "first frame phase")
    period = (48, 24)[channel]
    samples = struct.unpack_from(f"<{period}f", data)
    peak = samples.index(max(samples))
    require(all(abs(v - .12589 * math.cos(math.tau * (i - peak) / period)) < 2e-6
                for i, v in enumerate(samples)), "wrong Dummy tone")
    require(data[period * 4:] == data[:-period * 4], "PCM discontinuity")
    return hashlib.sha256(blob).hexdigest()


def one(parent, path):
    nodes = parent.findall(path)
    require(len(nodes) == 1, f"expected one {path}")
    return nodes[0]


def stamp(frame):
    return f"a{frame * 5880}"


def sources(region):
    return region.attrib["source-0"], region.attrib["source-1"]


def manifest(root, clips, *, captured_frames=None):
    """Connect the live layer/source IDs to the active playlist and whole-file regions."""
    count = len(clips)
    require(root.get("sample-rate") == "48000"
            and one(root, "TempoMap").get("superclocks-per-second") == "282240000", "time base")
    for key in ("punch-in", "punch-out"):
        require(one(root, f"Config/Option[@name='{key}']").get("value") == "1", "punch disabled")
    punch = one(root, "Locations/Location[@flags='IsAutoPunch']")
    require((punch.get("start"), punch.get("end")) == tuple(map(stamp, PUNCHES[count - 1])), "punch bounds")
    route = one(root, "Routes/Route[@name='Voice']")
    playlist = one(root, "Playlists/Playlist")
    require(playlist.get("orig-track-id") == route.attrib["id"] and
            route.get("audio-playlist") == playlist.attrib["id"], "inactive playlist")
    processors = route.findall("Processor[@type='lv2']")
    require([(p.get("unique-id"), p.get("active"), p.get("count")) for p in processors] ==
            [("urn:ardour:a-comp#stereo", "1", "1"), ("urn:dawlab:routing-delay", "1", "2")], "plugin chain")
    require(one(processors[0], "lv2/Port[@symbol='rat']").get("value") == "4", "ACE ratio")
    auto = one(processors[0], "Automation/AutomationList[@automation-id='parameter-4']")
    points = [f"{stamp(start + delta)} {value}" for start, _ in PUNCHES[::2]
              for delta, value in [(0, -8), (3500, -8), (6000, -42), (14000, -42)]]
    require(auto.get("state") == "Play" and auto.get("time-domain") == "AudioTime" and
            one(auto, "events").text.split() == " ".join(points).split(), "threshold automation")
    regions = sorted(playlist.findall("Region"), key=lambda r: int(r.attrib["layering-index"]))
    whole = root.findall("Regions/Region")
    media = root.findall("Sources/Source")
    by_id = {s.attrib["id"]: s for s in media}
    ids = {x.attrib["id"] for x in regions + whole + media}
    require(len(ids) == count * 4 and len(media) == count * 2
            and len(regions) == len(whole) == count, "region/source count")
    require({s for pair in map(sources, regions) for s in pair} == set(by_id), "reused source")
    rows = []
    for layer, r in enumerate(regions):
        start, end = PUNCHES[layer]
        if captured_frames is not None:
            # Early-stop controls have a shorter region but retain the full punch range.
            end = start + captured_frames
        pair = sources(r)
        require(r.get("layering-index") == str(layer) and (r.get("id"), *pair) == clips[layer], "live layer")
        original, = [w for w in whole if sources(w) == pair]
        for item, flag in [(r, "0"), (original, "1")]:
            require(item.get("whole-file") == flag and item.get("channels") == "2" and
                    (item.get("master-source-0"), item.get("master-source-1")) == pair, "source pair")
            require(item.get("start") == "a0" and item.get("length") ==
                    f"{stamp(end - start)}@{stamp(start)}", "region bounds")
        for side, sid in zip("LR", pair):
            s = by_id[sid]
            name = s.attrib["name"]
            require(s.find("xruns") is None, "source xrun")
            segment = one(s, "SegmentDescriptors/SegmentDescriptor")
            require(segment.get("time-domain") == "AudioTime" and segment.get("position") == "0" and
                    segment.get("duration") == str(end - start), "segment bounds")
            require(s.get("channel") == "0" and s.get("captured-for") == "Voice"
                    and s.get("natural-position") == stamp(start), "source timestamp")
            require(Path(name).name == name and name.endswith(f"%{side}.wav"), "channel file")
            rows.append((route.get("id"), playlist.get("id"), original.get("id"), sid, name))
    require(len({row[-1] for row in rows}) == len(rows), "reused file")
    return rows


def expect_failure(reason, check, *args):
    try:
        check(*args)
    except ValueError as error:
        if str(error) == reason:
            return
        raise
    raise RuntimeError(f"Missed negative control: {reason}")


def negative_controls(root, clips, blob, phase):
    # Mutate in memory only. First validate the exact inputs used for the controls.
    manifest(root, clips)
    length = PUNCHES[0][1] - PUNCHES[0][0]
    wave(blob, length, 0, phase)
    first = blob.index(b"data") + 8
    for offset, reason in [(first, "first frame phase"), (first + 4 * (length - 1), "PCM discontinuity")]:
        broken = bytearray(blob)
        broken[offset] ^= 1
        expect_failure(reason, wave, bytes(broken), length, 0, phase)
    # The shifted signal still has the right tone, length and phase continuity.
    shifted = bytearray(blob)
    last = first + 4 * length
    shifted[first:last] = blob[first + 4:last] + blob[last - 48 * 4:last - 47 * 4]
    expect_failure("first frame phase", wave, bytes(shifted), length, 0, phase)
    expect_failure("RIFF size", wave, blob[:-4], length, 0, phase)
    expect_failure("wrong Dummy tone", wave, blob, length, 1, phase)
    for path, key, value, reason in [
        ("Playlists/Playlist/Region", "length", f"{stamp(length - 1)}@{stamp(PUNCHES[0][0])}", "region bounds"),
        ("Playlists/Playlist/Region", "source-0", clips[1][1], "reused source"),
        ("Routes/Route[@name='Voice']", "audio-playlist", "wrong", "inactive playlist"),
        ("Sources/Source", "natural-position", "a0", "source timestamp"),
        ("Sources/Source/SegmentDescriptors/SegmentDescriptor", "duration", "1", "segment bounds"),
        ("Routes/Route[@name='Voice']/Processor[@type='lv2']", "active", "0", "plugin chain"),
        (".//AutomationList[@automation-id='parameter-4']", "state", "Off", "threshold automation"),
    ]:
        broken = ET.fromstring(ET.tostring(root))
        broken.find(path).set(key, value)
        expect_failure(reason, manifest, broken, clips)


def exercise(work, prefix, block):
    case = work / str(block)
    case.mkdir()
    (case / ".record-guard-synthetic").touch()
    audio = case / "Base/interchange/Base/audiofiles"
    clips, phases, rows, digests = [], [], [], []
    storage = {}
    for stage in range(3):
        lines = run_stage(work, prefix, case, block, stage)
        if stage:
            require(f"HISTORY {len(clips)}" in lines, "missing restored history")
        for trial in ((1, 2), (3, 4), ())[stage]:
            for key, target, size in [("CLIP", clips, 3), ("PHASE", phases, 2), ("FILE", digests, 2)]:
                match, = [line.split()[2:] for line in lines if line.startswith(f"{key} {trial} ")]
                require(len(match) == size, f"invalid {key} {trial}")
                target.append(tuple(match))
            current = manifest(ET.parse(case / f"take-{trial}.xml").getroot(), clips)
            require(current[:-2] == rows, f"previous take changed before take {trial}")
            rows = current
        if stage == 2:
            require(manifest(ET.parse(case / "reopened.xml").getroot(), clips) == rows, "reload changed media")
        root = ET.parse(case / "Base/Base.ardour").getroot()
        require(manifest(root, clips) == rows, "saved state changed")
        history = ET.parse(case / "Base/Base.history")
        adds = history.findall("UndoTransaction/StatefulDiffCommand/Changes/Regions/Add")
        require([node.get("id") for node in adds] == [clip[0] for clip in clips], "capture history")
        require({p.name for p in audio.iterdir()} == {r[-1] for r in rows}, "unexpected or missing files")
        for i, row in enumerate(rows):
            path = audio / row[-1]
            require(path.is_file() and not path.is_symlink(), "invalid media path")
            stat = path.stat()
            identity = (stat.st_dev, stat.st_ino)
            require(storage.setdefault(path, identity) == identity, f"replaced file {path}")
            trial, channel = divmod(i, 2)
            start, end = PUNCHES[trial]
            try:
                digest = wave(path.read_bytes(), end - start, channel, phases[trial][channel])
            except ValueError as error:
                raise ValueError(f"{path}: {error}") from error
            require(digest == digests[trial][channel], f"overwritten {path}")
        require(len(set(storage.values())) == len(rows), "aliased take files")
        print(f"VERIFIED block={block} stage={stage} layers={len(clips)} wav={len(rows)}", flush=True)
    negative_controls(root, clips, (audio / rows[0][-1]).read_bytes(), phases[0][0])
    print(f"PASS block={block} negative_controls=12", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--build-root", type=Path, default=HERE.parents[2], help="configured DAW Lab tree")
    parser.add_argument("--keep-under", type=Path, help="retain a unique test directory here, including on success")
    args = parser.parse_args()
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    work = Path(tempfile.mkdtemp(prefix="record-guard-", dir=args.keep_under)).resolve()
    print(f"Scratch {work}", flush=True)
    prefix = build(args.build_root.resolve(), work)
    print("libardour SHA256", hashlib.sha256((work / "libardour.so.3").read_bytes()).hexdigest(), flush=True)
    for block in (256, 512):
        exercise(work, prefix, block)
    if not args.keep_under:
        shutil.rmtree(work)
    print("PASS record_guard 8 takes, 16 WAV files, 4 history reloads")


if __name__ == "__main__":
    main()
