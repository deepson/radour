# SPDX-License-Identifier: GPL-3.0-or-later
"""Record, edit and reopen disposable stereo takes with libardour and Dummy (Linux)."""
import argparse
import ast
import hashlib
from pathlib import Path
import re
import shutil
import struct
import subprocess
import tempfile
import xml.etree.ElementTree as ET

ROOT = Path(__file__).resolve().parents[2]
FIRST, FRAMES, END = 2048, 8192, 16384
RATE = 48000


def require(condition, reason):
    if not condition:
        raise RuntimeError(reason)


def profile(folder):
    env = dict(PATH="/usr/bin:/bin", LC_ALL="C", TZ="UTC", ARDOUR_NO_PATCHFILES="1")
    for key in ("HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_DATA_HOME", "XDG_STATE_HOME",
                "XDG_RUNTIME_DIR", "TMPDIR", "LV2_PATH", "LADSPA_PATH", "LXVST_PATH", "VST_PATH",
                "VST3_PATH", "ARDOUR_SURFACES_PATH", "VAMP_PATH"):
        path = folder / key
        path.mkdir(mode=0o700, parents=True)
        env[key] = str(path)
    return env


def compile_probe(build, work):
    libs = build / "libs"
    cache = {}
    for line in (build / "c4che/_cache.py").read_text().splitlines():
        key, _, value = line.partition(" = ")
        if key in {"CXX", "CXXFLAGS", "DEFINES"} or key.startswith("INCLUDES_"):
            cache[key] = ast.literal_eval(value)
    env = profile(work / "compiler")
    includes = [ROOT / "libs/ardour/test", ROOT / "libs", libs]
    for base in (libs, ROOT / "libs"):
        for path in (base, base / "ctrl-interface"):
            includes.extend(p for p in path.iterdir() if p.is_dir())
    for key, paths in cache.items():
        if key.startswith("INCLUDES_"):
            includes.extend(p for p in paths if p)
    args = cache["CXX"] + cache["CXXFLAGS"] + ["-O1", "-Wno-deprecated-declarations", "-pthread"]
    args += ["-D" + d for d in cache["DEFINES"]] + ["-I" + str(p) for p in dict.fromkeys(includes)]
    args += [Path(__file__).resolve().with_suffix(".cc"), ROOT / "libs/ardour/test/test_ui.cc"]
    if any(d.startswith("LXVST_SUPPORT") for d in cache["DEFINES"]):
        args.append(ROOT / "libs/ardour/test/dummy_lxvst.cc")
    for lib in ("ardour", "evoral", "temporal", "pbd"):
        args.extend(["-L" + str(libs / lib), "-l" + lib])
    args += subprocess.check_output(["pkg-config", "--libs", "giomm-2.4", "libxml-2.0"],
                                    text=True, env=env).split()
    # Resolve SONAMEs in private storage without changing the configured build.
    for lib in libs.rglob("lib*.so"):
        info = subprocess.check_output(["readelf", "-d", lib], text=True, env=env)
        soname = re.search(r"SONAME.*?\[([^\]]+)\]", info)
        target = work / (soname[1] if soname else lib.name)
        if not target.exists():
            target.symlink_to(lib.resolve())
    env["LD_LIBRARY_PATH"] = str(work)
    subprocess.run(args + ["-o", work / "probe"], cwd=work, env=env, check=True)


def expected(take, channel):
    # The upper bits form a 16-sample waveform, the low bits identify the input.
    unit = [(f * 5 % 16 - 8) / 16 + (2 * take + channel + 1) / 65536 for f in range(16)]
    return struct.pack("<16f", *unit) * (FRAMES // 16)


def samples(path, channels):
    raw = path.read_bytes()
    require(struct.unpack_from("<4sI4s", raw) == (b"RIFF", len(raw) - 8, b"WAVE"), f"RIFF {path}")
    chunks, pos = {}, 12
    while pos < len(raw):
        tag, n = struct.unpack_from("<4sI", raw, pos)
        pos += 8
        require(pos + n <= len(raw) and tag not in chunks, f"invalid chunk {tag} in {path}")
        chunks[tag] = raw[pos:pos+n]
        pos += n + n % 2
    require(pos == len(raw) and struct.unpack_from("<HHIIHH", chunks[b"fmt "]) ==
            (3, channels, RATE, RATE * channels * 4, channels * 4, 32), f"not float32 WAV {path}")
    return chunks[b"data"]


def inspect(work, count):
    session = work / "Cycle"
    state, history = session / "Cycle.ardour", session / "Cycle.history"
    xml = ET.parse(state)
    tx = ET.parse(history).getroot()
    require(tx.tag == "UndoHistory" and len(tx) == count + 4, "incomplete saved history")
    lines = (work / "manifest").read_text().splitlines()
    playlists, takes = lines[:3], [line.split() for line in lines[3:]]
    require(len(takes) == count and len(set(playlists)) == 3, "bad capture manifest")
    route = xml.find("Routes/Route[@name='Voice']")
    require(route.get("audio-playlist") == playlists[0], "wrong saved selection")
    require([p.get("id") for p in xml.findall("Playlists/Playlist")] == playlists[:1], "used playlist")
    require(sorted(p.get("id") for p in xml.findall("UnusedPlaylists/Playlist")) == sorted(playlists[1:]),
            "unused playlists")
    scale, rem = divmod(int(xml.find("TempoMap").get("superclocks-per-second")), RATE)
    require(not rem and scale > 0, "time scale")

    def diff(index, playlist, added, removed):
        cmd = tx[index].find("StatefulDiffCommand")
        require(len(tx[index]) == 1 and cmd.get("obj-id") == playlist, f"history target {index}")
        actual = sorted((n.tag, n.get("id")) for n in cmd.find("Changes/Regions"))
        wanted = sorted([("Add", rid) for rid in added] + [("Remove", rid) for rid in removed])
        require(actual == wanted, f"history region IDs {index}")

    switch = tx[-1].find("MementoCommand")
    require(switch.get("obj-id") == route.get("id") and
            [r.get("audio-playlist") for r in switch] == [playlists[2], playlists[0]], "switch history")
    audio = session / "interchange/Cycle/audiofiles"
    sources = {n.get("id"): n.get("name") for n in xml.findall("Sources/Source")}
    hashes, files = set(), [state, history]
    for i, (whole, left, right) in enumerate(takes):
        diff(i, playlists[i % 3], [whole], [])
        for c, sid in enumerate((left, right)):
            name = sources[sid]
            require(Path(name).name == name, "nonlocal source")
            wav = audio / name
            data = samples(wav, 1)
            require(data == expected(i, c), f"PCM mismatch in take {i}, channel {c}")
            hashes.add(hashlib.sha256(data).digest())
            files.append(wav)
    require(len(hashes) == 2 * count and set(files[2:]) == set(audio.glob("*.wav")), "lost or reused WAV")
    for k, pid in enumerate(playlists):
        pl = xml.find(f".//Playlist[@id='{pid}']")
        require(pl.get("orig-track-id") == route.get("id"), "wrong owning track")
        regions = pl.findall("Region")
        require(len(regions) == count // 3 + 1, f"region count in playlist {k}")
        by_pair = {}
        for region in regions:
            pair = (region.get("source-0"), region.get("source-1"))
            by_pair.setdefault(pair, []).append(region)
        for i in range(k, count, 3):
            whole, left, right = takes[i]
            rows = by_pair.get((left, right), [])
            bounds = [0, FRAMES]
            if i == count - 3 + k:
                bounds.insert(1, 3301 + 137 * k)
                diff(count + k, pid, [r.get("id") for r in rows], [whole])
            else:
                require([r.get("id") for r in rows] == [whole], f"region ID for take {i}")
            wanted = [(f"a{a * scale}", f"a{(b-a)*scale}@a{(FIRST+a)*scale}") for a, b in zip(bounds, bounds[1:])]
            require(sorted((r.get("start"), r.get("length")) for r in rows) == sorted(wanted), f"bounds {i}")
    return {p: hashlib.sha256(p.read_bytes()).digest() for p in files}


def reject_damage(work, count):
    """Negative controls on a separate copy. Never feed corrupted XML to the engine."""
    copy = work / "controls"
    session = shutil.copytree(work / "Cycle", copy / "Cycle")
    shutil.copyfile(work / "manifest", copy / "manifest")
    inspect(copy, count)

    def rejected(path, changed, reason):
        original = path.read_bytes()
        path.write_bytes(changed)
        try:
            inspect(copy, count)
        except RuntimeError as exc:
            if reason not in str(exc):
                raise
        else:
            raise RuntimeError(f"accepted damage: {reason}")
        finally:
            path.write_bytes(original)

    path = session / "Cycle.ardour"
    xml = ET.parse(path)
    region = xml.find("UnusedPlaylists/Playlist/Region")
    ticks = int(xml.find("TempoMap").get("superclocks-per-second")) // RATE
    region.set("start", f"a{ticks}")
    rejected(path, ET.tostring(xml.getroot()), "bounds")
    path = session / "Cycle.history"
    history = ET.parse(path).getroot()
    history.remove(history[0])
    rejected(path, ET.tostring(history), "incomplete saved history")
    path = next((session / "interchange/Cycle/audiofiles").glob("*.wav"))
    raw = bytearray(path.read_bytes())
    raw[raw.index(samples(path, 1))] ^= 1
    rejected(path, raw, "PCM mismatch")
    print("PASS detected shifted source, missing transaction and one-bit audio change", flush=True)


def reference(work, count, required):
    tool = Path("/usr/bin/ardour9-export")
    dummy = Path("/usr/lib/ardour9/backends/libdummy_audiobackend.so")
    if not tool.is_file() or not dummy.is_file():
        require(not required, "missing stock ardour9-export or Dummy")
        print("SKIP stock Ardour (exporter or Dummy missing)")
        return
    job = work / "stock"
    env = profile(job)
    (job / "dummy").mkdir()
    (job / "dummy" / dummy.name).symlink_to(dummy)
    env["ARDOUR_BACKEND_PATH"] = str(job / "dummy")
    session = shutil.copytree(work / "Cycle", job / "Cycle")
    wav = job / "output.wav"
    subprocess.run([tool, "-s", str(RATE), "-b", "float", "-o", wav, session, "Cycle"],
                   cwd=job, env=env, timeout=90, check=True)
    data = samples(wav, 2)
    left, right = (expected(count - 3, c) for c in range(2))
    stereo = b"".join(left[j:j+4] + right[j:j+4] for j in range(0, len(left), 4))
    wanted = bytes(FIRST * 8) + stereo + bytes((END - FIRST - FRAMES) * 8)
    require(data == wanted, "stock export differs from expected top take or silence")
    print("PASS stock Ardour stereo PCM SHA-256", hashlib.sha256(data).hexdigest())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--build", type=Path, default=ROOT / "build")
    parser.add_argument("--mode", choices=["small", "large"], default="small")
    parser.add_argument("--stock", choices=["auto", "require", "off"], default="auto")
    args = parser.parse_args()
    count = 6 if args.mode == "small" else 120
    build = args.build.resolve()
    libs = build / "libs"
    with tempfile.TemporaryDirectory(prefix="take-cycle-") as directory:
        work = Path(directory)
        compile_probe(build, work)
        (work / ".cycle-sandbox").touch()
        for phase in ("record", "reopen"):
            env = profile(work / phase)
            env.update(LD_LIBRARY_PATH=directory, ARDOUR_DLL_PATH=str(libs),
                       ARDOUR_CONFIG_PATH=f"{ROOT}:{build}:{build}/gtk2_ardour",
                       ARDOUR_DATA_PATH=f"{ROOT}/share:{build}:{build}/gtk2_ardour",
                       ARDOUR_BACKEND_PATH=str(libs / "backends/dummy"),
                       ARDOUR_PANNER_PATH=str(libs / "panners"))
            subprocess.run([work / "probe", phase, str(count)], cwd=work, env=env,
                           check=True, timeout=60 if count == 6 else 600)
            files = inspect(work, count)
            if phase == "record":
                baseline = files
            else:
                require(files == baseline, "session, history or WAV changed on reopen")
        print(f"PASS 3 playlists, {count+3} regions, {2*count} distinct WAVs, exact XML and history", flush=True)
        if args.mode == "small":
            reject_damage(work, count)
        if args.stock != "off":
            reference(work, count, args.stock == "require")


if __name__ == "__main__":
    main()
