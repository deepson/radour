#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Render a synthetic voice track through the packaged Ardour engine and LV2 DSPs."""
import argparse
import hashlib
import math
from pathlib import Path
import resource
import runpy
import struct
import subprocess
import sys
import tempfile
import wave
import xml.etree.ElementTree as ET

HERE = Path(__file__).resolve().parent
studio = runpy.run_path(str(HERE / "test_lv2_in_studio.py"))
pcm = runpy.run_path(str(HERE.parent / "test_pcm.py"))
PROBES, check_maps, require = studio["PROBES"], studio["check_maps"], studio["require"]
RATE, FRAMES = pcm["RATE"], pcm["FRAMES"]
SNAPSHOTS = [p.name for p in PROBES] + ["bypass"]
PRESET = "873b5a40-a3a6-42bb-af9b-0b2ee505638c"


def run(box, work, phase):
    print(f"{phase}: isolated Dummy", flush=True)
    root = "/opt/Студия " + phase
    lua = HERE / "test_lv2_audio.lua"
    args = ["bwrap", "--unshare-all", "--die-with-parent", "--new-session", "--clearenv",
            "--ro-bind", "/usr/lib", "/usr/lib", "--symlink", "usr/lib", "/lib",
            "--ro-bind", "/lib64/ld-linux-x86-64.so.2", "/lib64/ld-linux-x86-64.so.2",
            "--symlink", "usr/bin", "/bin",
            "--ro-bind", "/usr/bin/bash", "/usr/bin/bash",
            "--ro-bind", "/usr/bin/readlink", "/usr/bin/readlink"]
    hidden = ("lv2", "calf", "lsp-plugins", "ardour9", "ladspa", "lxvst", "vst",
              "vst3", "clap", "wine", "yabridge")
    for base in ("/usr/lib", "/usr/lib/x86_64-linux-gnu"):
        for folder in hidden:
            path = base + "/" + folder
            if Path(path).is_dir():
                args += ["--tmpfs", path]
    args += ["--dev", "/dev", "--proc", "/proc", "--tmpfs", "/tmp", "--dir", "/empty",
             "--dir", "/tmp/home", "--perms", "0700", "--dir", "/tmp/runtime",
             "--ro-bind", str(box), root, "--ro-bind", str(lua), "/test.lua",
             "--bind", str(work), "/work", "--chdir", "/work"]
    if (box / "runtime").is_dir():
        args += ["--tmpfs", root + "/runtime"]
    env = {"HOME": "/tmp/home", "TMPDIR": "/tmp", "XDG_RUNTIME_DIR": "/tmp/runtime",
           "PATH": "/usr/bin:/bin", "LC_ALL": "C.UTF-8", "TZ": "UTC", "OMP_NUM_THREADS": "1",
           "ARDOUR_EXPORT_FORMATS_PATH": "/work/preset"}
    for kind in ("CACHE", "CONFIG", "STATE", "DATA"):
        env["XDG_" + kind + "_HOME"] = "/tmp/" + kind.lower()
    for kind in ("LV2", "LADSPA", "LXVST", "VST", "VST3", "VAMP", "CLAP"):
        env[kind + "_PATH"] = "/empty"
    for key, value in env.items():
        args += ["--setenv", key, value]
    # Stop getopt before the negative EQ gain. Never run outside bubblewrap.
    args += ["--", root + "/bin/ardour9-lua", "--", "/test.lua", phase, str(FRAMES), PRESET]
    for probe in PROBES:
        args += [probe.name, probe.uri, str(probe.ordinal), str(probe.port), str(probe.first)]
    result = subprocess.run(args, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                            stderr=subprocess.STDOUT, encoding="utf-8", errors="replace",
                            env={"PATH": "/usr/bin:/bin"}, timeout=90)
    lines = result.stdout.splitlines()
    diagnostics = "\n".join(line for line in lines if not line.startswith("MAP|"))
    require(result.returncode == 0 and lines.count("COMPLETE|" + phase) == 1,
            f"{phase}: bwrap/luasession exit {result.returncode}\n{diagnostics[-3000:]}")
    if phase == "seed":
        return
    check_maps(root, lines, False)
    exports = [line[7:] for line in lines if line.startswith("EXPORT|")]
    expected = ["dry", *SNAPSHOTS] if phase == "render" else [phase + "-reload"]
    require(exports == expected, f"{phase}: missing exports {exports}\n{diagnostics[-2000:]}")


def seed(work, box):
    # Reuse the packaged float format (session rate, no normalization or dither).
    preset = ET.Element("ExportPreset", id=PRESET, name="Voice PCM")
    ET.SubElement(preset, "ExportFormat", id="20b4ab09-6452-4cb3-bd66-b921cdbd2942")
    filename = ET.SubElement(preset, "ExportFilename")
    ET.SubElement(filename, "Folder", relative="1", path="export")
    for field in ("label", "session", "snapshot", "timespan", "revision", "time", "date"):
        ET.SubElement(filename, "Field", name=field, enabled="1" if field == "timespan" else "0")
    (work / "preset").mkdir()
    ET.ElementTree(preset).write(work / "preset/voice.preset", encoding="utf-8", xml_declaration=True)
    run(box, work, "seed")
    session = work / "Voice"
    path = (session / "Voice.ardour").resolve(strict=True)
    audio = (session / "interchange/Voice/audiofiles/Voice.wav").resolve()
    require(path.is_relative_to(work) and audio.is_relative_to(work), "external fixture path")
    # Independent channels, a 500 ms pause and a partial final render block.
    samples = [round(peak * math.sin(math.tau * hz * frame / RATE))
               if 12000 <= frame < 36000 or 60000 <= frame < 84000 else 0
               for frame in range(FRAMES) for peak, hz in ((8192, 431), (6144, 773))]
    with wave.open(str(audio), "wb") as stream:
        stream.setparams((2, 2, RATE, FRAMES, "NONE", "not compressed"))
        stream.writeframes(struct.pack(f"<{len(samples)}h", *samples))

    # Seed only the synthetic media and fade settings, as in test_pcm.py.
    # All inserts, snapshots, bypass changes and exports go through Ardour.
    xml = ET.parse(path)
    root = xml.getroot()
    counter = int(root.get("id-counter"))

    def new_id():
        nonlocal counter
        counter += 1
        return str(counter)

    for option in ("use-region-fades", "use-transport-fades", "use-monitor-fades"):
        xml.find(f'Config/Option[@name="{option}"]').set("value", "0")
    ticks = int(xml.find("TempoMap").get("superclocks-per-second"))
    end = f"a{FRAMES * ticks // RATE}"
    region = dict(name="Tone", type="audio", channels="2", start="a0",
                  length=f"{end}@a0", opaque="1", muted="0")
    region.update({"fade-in-active": "0", "fade-out-active": "0", "scale-amplitude": "1"})
    for channel in range(2):
        source_id = new_id()
        ET.SubElement(xml.find("Sources"), "Source", name=audio.name, type="audio",
                      channel=str(channel), id=source_id, flags="CanRename", origin="", gain="1")
        region[f"source-{channel}"] = region[f"master-source-{channel}"] = source_id
    ET.SubElement(xml.find("Regions"), "Region", region, id=new_id()).set("whole-file", "1")
    ET.SubElement(xml.find("Playlists/Playlist"), "Region", region, id=new_id()).set("whole-file", "0")
    root.set("id-counter", str(counter))
    xml.write(path, encoding="utf-8", xml_declaration=True)
    return struct.pack(f"<{len(samples)}f", *(s / 32768 for s in samples))


def read_export(work, name):
    path = (work / "exports" / (name + ".wav")).resolve(strict=True)
    require(path.is_relative_to(work), f"external export: {path}")
    # Reuse the PCM regression's checked RIFF reader. Ignore timestamped BWF metadata.
    return pcm["payload"](path, "float")


def verify_gain(probe, dry, wet):
    require(len(wet) == len(dry) == FRAMES * 8, f"{probe.name}: wrong PCM length")
    require(dry != wet, f"{probe.name}: wet PCM unchanged")
    gain = 10 ** (probe.first / 20) if probe.name == "EQ10Q" else probe.first
    # EQ10Q's dB conversion is approximate. Test its absolute signal error,
    # including transients, within 1e-6 FS. Reload always requires byte equality.
    limit = 1e-6 if probe.name == "EQ10Q" else 1e-7
    peak_error = power = cross = 0.0
    pairs = zip(struct.iter_unpack("<f", dry), struct.iter_unpack("<f", wet))
    for i, ((x,), (y,)) in enumerate(pairs):
        if not math.isfinite(y) or abs(y) >= 1:
            raise RuntimeError(f"{probe.name}: invalid sample {i}: {y}")
        if 36000 <= i // 2 < 60000 and y != 0:
            raise RuntimeError(f"{probe.name}: non-silent pause at sample {i}")
        peak_error = max(peak_error, abs(y - x * gain))
        power += x * x
        cross += x * y
    require(power > 0 and peak_error <= limit, f"{probe.name}: max error {peak_error} > {limit}")
    print(f"{probe.uri}  gain={cross / power:.9f}  peak error={peak_error:.3g}")


def exercise(box, work):
    reference = seed(work, box)
    run(box, work, "render")
    dry = read_export(work, "dry")
    require(dry == reference and any(dry), "dry export differs from the synthetic input")
    renders = {name: read_export(work, name) for name in SNAPSHOTS}
    for probe in PROBES:
        verify_gain(probe, dry, renders[probe.name])
    require(renders["bypass"] == dry, "bypass differs from dry")
    for name in SNAPSHOTS:
        require(not (work / "exports" / f"{name}-reload.wav").exists(), "unexpected prior export")
        run(box, work, name)
        restored = read_export(work, name + "-reload")
        require(restored == renders[name], f"{name}: PCM changed on reload")
        print(f"  identical PCM sha256={hashlib.sha256(restored).hexdigest()}")
    print(f"PASS: {FRAMES} stereo frames at {RATE} Hz, 3 effects, 4 exact reloads, bypass = dry")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("box", type=Path, help="unpacked extended DAW Lab installation")
    args = parser.parse_args()
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    try:
        box = args.box.resolve(strict=True)
        require((box / "bin/ardour9-lua").is_file(), f"missing packaged launcher in {box}")
        with tempfile.TemporaryDirectory(prefix="studio-pcm-", dir="/tmp") as directory:
            exercise(box, Path(directory))
    except (OSError, RuntimeError, subprocess.TimeoutExpired, ET.ParseError,
            KeyError, ValueError, struct.error, wave.Error) as e:
        sys.exit(f"FAIL: {e}")
