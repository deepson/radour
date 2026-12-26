# SPDX-License-Identifier: GPL-3.0-or-later
"""Synthetic, headless four-output export. No changes to Ardour or user profiles."""
import argparse
import ast
import hashlib
import json
import math
from pathlib import Path
import re
import shutil
import struct
import subprocess
import tempfile
import wave
import xml.etree.ElementTree as ET

import bootstrap
import session
from core_probe import identity, require

HERE = Path(__file__).resolve().parent
FRAMES = 96037
RATE = 48000
PARTS = {"01-voice-a": 1, "02-voice-b": 1, "03-music": 2, "04-mix": 2}
ROUTES = {"Voice A": (0,), "Voice B": (1,), "Music": (2, 3)}
LAYOUTS = {"center": ((1, 2), (1, 2)), "a-left": ((1,), (2,)), "b-left": ((2,), (1,))}


def compile_client(build, tree):
    """Compile just one client. Reuse the local session-utils object and shared libraries."""
    config = {}
    libs = tree / "build/libs"
    cli = tree / "build/session_utils"
    for line in (tree / "build/c4che/_cache.py").read_text().splitlines():
        key, _, value = line.partition(" = ")
        if key in ("CXXFLAGS", "DEFINES") or key.startswith("INCLUDES_"):
            config[key] = ast.literal_eval(value)
    includes = [tree / "libs/ardour", libs / "ardour", tree / "session_utils",
                tree / "libs/ctrl-interface/control_protocol", tree / "libs", libs, libs / "pbd"]
    for parent in (tree / "libs", tree / "libs/tk"):
        includes.extend(sorted(p for p in parent.iterdir() if p.is_dir()))
    for key, values in config.items():
        if key.startswith("INCLUDES_"):
            includes.extend(values)
    env = dict(PATH="/usr/bin:/bin", LC_ALL="C", HOME=build, TMPDIR=build)
    deps = subprocess.check_output(["readelf", "-d", cli / "dawlab9-export"], env=env, text=True)
    names = re.findall(r"NEEDED.*?\[([^]]+)\]", deps)
    dirs = [libs / "tk/suil", libs / "ctrl-interface/control_protocol", *sorted(libs.glob("*"))]
    command = ["g++", *["-I" + str(p) for p in dict.fromkeys(includes)], *config["CXXFLAGS"],
               *["-D" + d for d in config["DEFINES"]], "-O0", "-g0", "-Wno-deprecated-declarations",
               HERE / "stems.cc", cli / "common.cc.1.o", *["-L" + str(p) for p in dirs if p.is_dir()],
               *["-l:" + name for name in names if not name.startswith("ld-linux")], "-lsndfile",
               "-o", build / "stems"]
    subprocess.run(command, cwd=build, env=env, check=True)


def signals():
    # Separate tones + low-bit markers. Odd samples and disjoint levels
    # avoid exact zero in a stem or accidental cancellation in the mix.
    result = []
    for i in range(FRAMES):
        a = round(88000 * math.sin(math.tau * 223 * i / RATE))
        b = round(112000 * math.sin(math.tau * 367 * i / RATE))
        l = round(49000 * math.sin(math.tau * 541 * i / RATE))
        r = round(51000 * math.sin(math.tau * 739 * i / RATE))
        result.append((a * 16 + 1, b * 16 + 3, l * 16 + 7, r * 16 + 9))
    return result


def setup(work, box, tree, build):
    binds = session.runtime(box, bootstrap.package(box))
    binds[binds.index("/pkg/libardour.so.3") - 1] = (tree / "build/libs/ardour/libardour.so").resolve(strict=True)
    binds += ["--ro-bind", HERE / "stems.lua", "/stems.lua", "--ro-bind", build / "stems", "/pkg/stems"]
    seed = work / "seed"
    (seed / "empty").mkdir(parents=True)
    (seed / ".d10-dummy").touch()
    log = session.run(seed, binds, "seed", seed / "empty", "/pkg/luasession", "/stems.lua")
    require("D10 created" in log, "Dummy session creation", log)
    data = signals()
    state = seed / "Parts/Parts.ardour"
    xml = ET.parse(state)
    doc = xml.getroot()
    ids = iter(range(int(doc.get("id-counter")) + 1, 2**63))
    doc.set("session-range-is-free", "0")
    doc.find('Config/Option[@name="default-time-domain"]').set("value", "AudioTime")
    for key in ("region", "transport", "monitor"):
        doc.find(f'Config/Option[@name="use-{key}-fades"]').set("value", "0")
    ticks = int(doc.find("TempoMap").get("superclocks-per-second")) // RATE
    extent = f"a{ticks * FRAMES}"
    for name, mapping in ROUTES.items():
        wav = seed / "Parts/interchange/Parts/audiofiles" / (name + ".wav")
        with wave.open(str(wav), "wb") as stream:
            stream.setparams((len(mapping), 3, RATE, FRAMES, "NONE", "not compressed"))
            stream.writeframes(b"".join(row[c].to_bytes(3, "little", signed=True) for row in data for c in mapping))
        region = dict(name=name, type="audio", channels=str(len(mapping)), start="a0", position="a0",
                      length=f"{extent}@a0", opaque="1", muted="0", gain="1")
        region.update({"fade-in-active": "0", "fade-out-active": "0", "scale-amplitude": "1"})
        for ch in range(len(mapping)):
            sid = str(next(ids))
            ET.SubElement(doc.find("Sources"), "Source", name=wav.name, type="audio",
                          channel=str(ch), id=sid, flags="CanRename", origin="", gain="1")
            region[f"source-{ch}"] = region[f"master-source-{ch}"] = sid
        ET.SubElement(doc.find("Regions"), "Region", region, id=str(next(ids))).set("whole-file", "1")
        pid = doc.find(f'Routes/Route[@name="{name}"]').get("audio-playlist")
        pl = doc.find(f'Playlists/Playlist[@id="{pid}"]')
        ET.SubElement(pl, "Region", region, id=str(next(ids))).set("whole-file", "0")
    ET.SubElement(doc.find("Locations"), "Location", id=str(next(ids)), name="session",
                  start="a0", end=extent, flags="IsSessionRange", locked="0")
    doc.set("id-counter", str(next(ids)))
    xml.write(state, encoding="utf-8", xml_declaration=True)
    return data, binds


def route(case, layout):
    state = case / "Parts/Parts.ardour"
    xml = ET.parse(state)
    master = xml.findall('Routes/Route[@name="Master"]/IO[@direction="Input"]/Port')
    require(len(master) == 2, "Expected stereo Master")
    for name, destinations in zip(("Voice A", "Voice B"), LAYOUTS[layout], strict=True):
        port, = xml.findall(f'Routes/Route[@name="{name}"]/IO[@direction="Output"]/Port')
        for child in port.findall("Connection"):
            port.remove(child)
        for channel, input_port in enumerate(master, 1):
            for old in input_port.findall("Connection"):
                if old.get("other") == port.get("name"):
                    input_port.remove(old)
            if channel in destinations:
                ET.SubElement(port, "Connection", other=input_port.get("name"))
                ET.SubElement(input_port, "Connection", other=port.get("name"))
    xml.write(state, encoding="utf-8", xml_declaration=True)


def reference(case, data, layout, start, end):
    folder = case / "reference"
    folder.mkdir()
    out = {name: bytearray() for name in PARTS}
    voice_a, voice_b = LAYOUTS[layout]
    for a, b, l, r in data[start:end]:
        # Post-fader outputs. The two mono sends enter the selected
        # Master inputs directly. No panner, resampling or trimming.
        a, b, l, r = a / 2**23, b / 2**24, l / 2**24, r / 2**24
        mix = tuple(0.5 * (music + (a if ch in voice_a else 0) + (b if ch in voice_b else 0))
                    for ch, music in enumerate((l, r), 1))
        for name, values in zip(PARTS, ((a,), (b,), (l, r), mix), strict=True):
            out[name].extend(struct.pack("<" + "f" * len(values), *values))
    for name, pcm in out.items():
        (folder / f"{name}.f32").write_bytes(pcm)
    return out


def inspect_wav(path, channels, frames, expected):
    """Check RIFF independently of the libsndfile reader in the client."""
    raw = path.read_bytes()
    require(raw[:4] == b"RIFF" and raw[8:12] == b"WAVE" and int.from_bytes(raw[4:8], "little") == len(raw) - 8,
            f"{path.name}: RIFF length")
    pos, chunks = 12, {}
    while pos < len(raw):
        require(pos + 8 <= len(raw), "Short chunk")
        key, size = struct.unpack_from("<4sI", raw, pos)
        pos += 8
        require(key not in chunks and pos + size <= len(raw), "Duplicate or incomplete chunk")
        chunks[key] = raw[pos:pos + size]
        pos += size + (size & 1)
    require(pos == len(raw) and chunks.get(b"fact") == struct.pack("<I", frames), f"{path.name}: frame count")
    wanted = struct.pack("<HHIIHH", 3, channels, RATE, RATE * channels * 4, channels * 4, 32)
    require(chunks.get(b"fmt ") == wanted, f"{path.name}: unexpected channels or sample format")
    data = chunks.get(b"data", b"")
    require(len(data) == frames * channels * 4 and data == expected, f"{path.name}: PCM mismatch")
    # Every sample of this fixture is nonzero, including both boundaries.
    # This invariant is specific to these test signals, not a silence trimmer.
    zeros = [0] * channels
    peak = [0.0] * channels
    for samples in struct.iter_unpack("<" + "f" * channels, data):
        for index, value in enumerate(samples):
            require(math.isfinite(value) and abs(value) < 1, "Invalid level")
            zeros[index] += value == 0
            peak[index] = max(peak[index], abs(value))
    require(not any(zeros), f"{path.name}: extra silence")
    return dict(name=path.name, channels=channels, frames=frames, silent_samples_per_channel=zeros, peak=peak,
                pcm_sha256=hashlib.sha256(data).hexdigest(), wav_sha256=hashlib.sha256(raw).hexdigest())


def invoke(work, binds, data, delivery, label, layout, start, end, fault=None):
    case = work / label
    shutil.copytree(work / "seed", case)
    route(case, "a-left" if fault == "routing" else layout)
    expected = reference(case, data, layout, start, end)
    if fault == "silence":
        # Move Voice A to one sample AFTER the selected start in the private session.
        state = case / "Parts/Parts.ardour"
        xml = ET.parse(state)
        ticks = int(xml.find("TempoMap").get("superclocks-per-second")) // RATE
        region = xml.find('Playlists/Playlist/Region[@name="Voice A"]')
        # Ardour 9 stores the timeline position in the timecnt anchor.
        # Trim the same prefix at source so only the first selected frame is missing.
        anchor = f"a{(start + 1) * ticks}"
        region.set("start", anchor)
        region.set("position", anchor)
        region.set("length", f"a{(FRAMES - start - 1) * ticks}@{anchor}")
        xml.write(state, encoding="utf-8", xml_declaration=True)
    inputs = {p: identity(p) for p in (case / "Parts/interchange/Parts/audiofiles").glob("*.wav")}
    before = {p: identity(p) for p in delivery.iterdir() if p.is_file()}
    children = set(delivery.iterdir())
    targets = {delivery / (name + ".wav") for name in PARTS}
    require(len(inputs) == 3, "Wrong number of input files")
    cmd = session.sandbox(case, [*binds, "--bind", delivery, "/delivery"], "render", case / "empty")
    cmd += ["--setenv", "LD_BIND_NOW", "1", "/pkg/stems", str(start), str(end), fault or "ok"]
    proc = subprocess.run(cmd, env={"PATH": "/usr/bin:/bin", "LC_ALL": "C"}, cwd=case,
                          stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=30)
    log = proc.stdout.decode(errors="replace")
    require(proc.returncode == int(fault is not None) and ("D10 published 4" in log) == (fault is None), label, log)
    require(all(identity(p) == previous for p, previous in inputs.items()), "Input changed")
    require(set(delivery.iterdir()) == (children if fault else children | targets), "Unexpected output files")
    for path, stamp in before.items():
        if fault or path not in targets:
            require(identity(path) == stamp, f"{label} changed {path.name}")
        else:
            require(identity(path)[:2] != stamp[:2], "Successful replacement did not exchange inodes")
    record = dict(test=label, layout=layout, start=start, end_exclusive=end, exit_code=proc.returncode)
    if fault:
        reason = dict(short="export aborted", routing="PCM mismatch 04-mix frame=0",
                      channels="wrong geometry 01-voice-a channels=2 frames=257",
                      silence="PCM mismatch 01-voice-a frame=0 channel=0 got=0.000000", blocked="Not a writable single-link")
        require("D10 refused " + reason[fault] in log, label, log)
        if fault == "short":
            require("SndfileWriter" in log and "File too large" in log, label, log)
        return dict(record, refusal=reason[fault], previous_files_preserved=True)
    files = [inspect_wav(delivery / (name + ".wav"), count, end - start, expected[name])
             for name, count in PARTS.items()]
    return dict(record, files=files)


def deliver_new(staged, folder):
    """Publish four verified files and the report last, never replace shared names."""
    linked = []
    try:
        for name in [*(key + ".wav" for key in PARTS), "report.json"]:
            source, target = staged / name, folder / name
            target.hardlink_to(source)
            linked.append((source, target))
    except BaseException as exc:
        incomplete = []
        for source, target in reversed(linked):
            try:
                if target.is_symlink() or not target.samefile(source):
                    incomplete.append(target.name)
                    continue
                target.unlink()
            except FileNotFoundError:
                continue
            except OSError:
                incomplete.append(target.name)
        if incomplete:
            raise RuntimeError(f"Check these delivery files after failed rollback: {incomplete}") from exc
        raise


def checks(work, binds, data):
    shared = work / "Доставка звука"
    shared.mkdir()
    (shared / "keep.txt").write_text("unrelated file\n")
    results = []

    def run(label, layout, start, end, fault=None):
        result = invoke(work, binds, data, shared, label, layout, start, end, fault)
        if "files" in result:
            result["pcm_sha256"] = [f["pcm_sha256"] for f in result.pop("files")]
        results.append(result)
        return result

    # Start empty, then keep the same existing WAVs through independent failures.
    run("empty-short-write", "center", 1379, 73412, "short")
    run("center", "center", 1379, 73412)
    run("previous-short-write", "center", 1379, 73412, "short")
    run("misrouted-master", "center", 1379, 73412, "routing")
    run("leading-silence", "center", 1379, 73412, "silence")
    run("duplicate-voice-channel", "a-left", 1023, 1280, "channels")
    ab = run("fragment-ab", "a-left", 1023, 1280)
    ba = run("fragment-ba", "b-left", 1023, 1280)
    require(ab["pcm_sha256"][:3] == ba["pcm_sha256"][:3] and
            ab["pcm_sha256"][3] != ba["pcm_sha256"][3], "Voice layout did not affect just Master")
    run("last-frame", "center", FRAMES - 1, FRAMES)
    run("whole", "center", 0, FRAMES)
    # A directory is not a replaceable file. Check its nested payload too.
    blocked = work / "blocked"
    shutil.copytree(shared, blocked, ignore=shutil.ignore_patterns("04-mix.wav"))
    (blocked / "04-mix.wav").mkdir()
    protected = blocked / "04-mix.wav/previous.wav"
    stamp = identity(shutil.copyfile(shared / "04-mix.wav", protected))
    results.append(invoke(work, binds, data, blocked, "directory-conflict", "center", 0, 257, "blocked"))
    require(identity(protected) == stamp and set(protected.parent.iterdir()) == {protected}, "Directory clobbered")
    # Final no-clobber policy for a shared folder is stricter than the
    # replacement rehearsal on our own disposable takes above.
    (shared / "report.json").write_text("{}")
    for occupied in ("03-music.wav", "report.json"):
        collision = work / ("conflict-" + occupied)
        collision.mkdir()
        (collision / "keep.txt").write_text("unrelated")
        shutil.copyfile(shared / occupied, collision / occupied)
        old = {p: identity(p) for p in collision.iterdir()}
        try:
            deliver_new(shared, collision)
        except FileExistsError:
            require({p: identity(p) for p in collision.iterdir()} == old, "Delivery rollback failed")
        else:
            raise RuntimeError("Shared name replaced")
        results.append(dict(test="conflict-" + occupied, previous_files_preserved=True))
    return results


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tree", type=Path, required=True, help="trusted local ArdourFork with native build")
    parser.add_argument("--box", type=Path, required=True, help="read-only candidate-40")
    parser.add_argument("--layout", choices=tuple(LAYOUTS), default="center", help="voice routing to Master")
    parser.add_argument("--start", type=int, default=1379, help="first included frame")
    parser.add_argument("--end", type=int, default=73412, help="first excluded frame")
    parser.add_argument("--output-dir", type=Path, help="absolute destination, refuses existing filenames")
    args = parser.parse_args()
    require(0 <= args.start < args.end <= FRAMES, f"Expected 0 <= start < end <= {FRAMES}")
    dest = args.output_dir
    if dest is not None:
        require(dest.is_absolute() and dest.resolve() == dest and dest.parent.is_dir() and
                (not dest.exists() or dest.is_dir()), "Select an absolute test directory without symlinks")
    tree, box = args.tree.resolve(strict=True), args.box
    bootstrap.package(box)
    with tempfile.TemporaryDirectory(prefix="d6-stems-", dir="/tmp") as name:
        work = Path(name)
        library = tree / "build/libs/ardour/libardour.so"
        original_library = identity(library)
        compile_client(work, tree)
        data, binds = setup(work, box, tree, work)
        results = checks(work, binds, data)
        if dest is None:
            dest = Path(tempfile.mkdtemp(prefix="d6-delivery-", dir="/tmp"))
        else:
            dest.mkdir(mode=0o700, exist_ok=True)
        # Bind only the new private directory into Dummy, never its parent.
        with tempfile.TemporaryDirectory(prefix=".d10-delivery-", dir=dest) as pending:
            staged = Path(pending)
            selected = invoke(work, binds, data, staged, "selected", args.layout, args.start, args.end)
            require(identity(library) == original_library, "Local library changed during acceptance")
            report = dict(status="pass", synthetic=True, backend="Dummy", rate=RATE, format="WAV float32",
                          libardour_sha256=original_library[-1].hex(),
                          gains={"Voice A": 1.0, "Voice B": 0.5, "Music": 0.5, "Master": 0.5},
                          directory=str(dest), range_frames=args.end - args.start, selected=selected,
                          voice_to_master_channels=dict(zip(("Voice A", "Voice B"), LAYOUTS[args.layout], strict=True)),
                          checks=results)
            text = json.dumps(report, indent=2, ensure_ascii=False, allow_nan=False)
            with (staged / "report.json").open("x", encoding="utf-8") as file:
                print(text, file=file)
            deliver_new(staged, dest)
    print(text)


if __name__ == "__main__":
    try:
        main()
    except Exception as exc:
        print(json.dumps(dict(status="fail", error=str(exc)), ensure_ascii=False))
        raise SystemExit(1)
