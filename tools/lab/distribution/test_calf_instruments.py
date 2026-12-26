#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Calf banks, LV2 state and a real disposable DAW Lab MIDI track. Linux x86-64."""
import argparse
import hashlib
import json
import math
from pathlib import Path
import re
import shlex
import subprocess as sp
import sys
import tempfile
import xml.etree.ElementTree as ET

HERE = Path(__file__).resolve()
BUNDLE = "lib/ardour9/LV2/calf.lv2"
BANKS = ("Crackle", "Crinkle", "Hum", "Motor", "Noise", "Rumble", "Static")
SOUND = f"/package/{BUNDLE}/resources/sf2/Hum.sf2"
PLUGIN = "http://calf.sourceforge.net/plugins/Fluidsynth"


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def inventory(kit):
    data = json.loads((kit / "share/dawlab/lv2.json").read_text())
    calf = kit / BUNDLE
    assets = calf / "resources/sf2"
    expected = {name + ".sf2" for name in BANKS}
    require({p.name for p in assets.glob("*.sf2")} == expected, "Unexpected Calf bank set")
    paths = data["bundles"]["calf.lv2"]["resources"]["compiled_soundfonts"]
    require(set(paths) <= {"/usr/share/calf/sf2/" + name for name in expected}, "Check Calf resource paths")
    hashes = {}
    for file in [calf / "calf.so", *(assets / name for name in sorted(expected))]:
        require(file.is_file() and not file.is_symlink() and file.resolve() == file,
                f"Expected regular packaged file: {file.name}")
        record = data["files"]["lib/lv2/calf.lv2/" + str(file.relative_to(calf))]
        hashes[file.name] = sha(file)
        require(record["sha256"] == hashes[file.name] and record["size"] == file.stat().st_size,
                f"Packaged file mismatch: {file.name}")
    return hashes, sorted(paths)


def compile_probe(temp):
    env = {"HOME": str(temp), "TMPDIR": str(temp), "PATH": "/usr/bin:/bin", "LC_ALL": "C"}
    flags = sp.check_output(["pkg-config", "--cflags", "--libs", "lilv-0", "lv2"],
                            text=True, env=env, timeout=10)
    exe = temp / "probe"
    sp.run(["g++", "-std=c++17", "-Wall", "-Wextra", "-Werror", HERE.with_suffix(".cc"),
            "-o", exe, *shlex.split(flags)], check=True, env=env, timeout=60)
    return exe


def sandbox(kit, work, phase, *, probe=None, mount=None):
    """No /usr/share, /etc, /home, /run or system plugin bank is inherited."""
    root = "/relocated" if phase in ("moved", "alias") else "/package"
    lib = root + "/lib/ardour9"
    bank = kit / BUNDLE
    env = {"HOME": "/tmp/home", "TMPDIR": "/tmp", "XDG_RUNTIME_DIR": "/tmp/runtime",
           "LV2_PATH": lib + "/LV2", "DAWLAB_CALF_TEST": "1", "OMP_NUM_THREADS": "1",
           "LC_ALL": "C", "TZ": "UTC"}
    args = ["bwrap", "--unshare-all", "--die-with-parent", "--new-session", "--clearenv",
            "--ro-bind", "/usr/lib", "/usr/lib", "--symlink", "usr/lib", "/lib",
            "--symlink", "usr/lib", "/lib64", "--proc", "/proc", "--dev", "/dev",
            "--tmpfs", "/tmp", "--dir", "/tmp/home", "--perms", "0700", "--dir", "/tmp/runtime",
            "--bind", work, "/work", "--chdir", "/work"]
    for folder in ("lv2", "calf", "ardour9", "ladspa", "lxvst", "vst", "vst3", "clap"):
        path = Path("/usr/lib") / folder
        if path.is_dir():
            args += ["--tmpfs", path]
    if probe:
        args += ["--ro-bind", probe, "/probe"]
        if mount:
            # Positive controls use only the very same files from the package.
            args += ["--ro-bind", bank / "resources" / mount, "/usr/share/calf/" + mount]
        cmd = ["/probe", phase]
    else:
        env.update(ARDOUR_DLL_PATH=lib, ARDOUR_DATA_PATH=root + "/share/ardour9",
                   ARDOUR_CONFIG_PATH=root + "/etc/ardour9", LD_LIBRARY_PATH=lib)
        args += ["--ro-bind", kit / "lib/ardour9", lib, "--tmpfs", lib + "/backends",
                 "--ro-bind", kit / "lib/ardour9/backends/libdummy_audiobackend.so",
                 lib + "/backends/libdummy_audiobackend.so", "--tmpfs", lib + "/LV2",
                 "--ro-bind", kit / "share/ardour9", root + "/share/ardour9",
                 "--ro-bind", kit / "etc/ardour9", root + "/etc/ardour9",
                 "--ro-bind", HERE.with_suffix(".lua"), "/test.lua"]
        if phase == "create":
            args += ["--ro-bind", work.parent / "preset.lv2", lib + "/LV2/test.lv2"]
        if phase == "alias":
            args += ["--ro-bind", bank / "resources/sf2", str(Path(SOUND).parent)]
        cmd = [lib + "/luasession", "--", "/test.lua", phase, root]
    args += ["--ro-bind", bank, root + "/" + BUNDLE]
    if phase == "masked":
        args += ["--tmpfs", root + "/" + BUNDLE + "/resources/sf2"]
    for key, value in env.items():
        args += ["--setenv", key, value]
    run = sp.run([*args, "--", *cmd], stdin=sp.DEVNULL, capture_output=True, timeout=40,
                 env={"PATH": "/usr/bin:/bin"}, text=True, errors="replace")
    require(run.returncode == 0, f"{phase} returned {run.returncode}\n{run.stdout[-600:]}\n{run.stderr[-900:]}")
    return run.stdout, run.stderr


def measurements(output):
    rows = {}
    for line in output.splitlines():
        if line.startswith("PCM\t"):
            _, label, *values = line.split("\t")
            nums = list(map(float, values))
            require(len(nums) == 5 and all(math.isfinite(x) and x >= 0 for x in nums)
                    and label not in rows, f"Bad PCM report: {line}")
            rows[label] = nums
    return rows


def instrument(kit, work, exe):
    work.mkdir()
    result = {}
    for phase in ("create", "reopen", "masked"):
        rows = measurements(sandbox(kit, work, phase, probe=exe)[0])
        if phase == "create":
            default_peak = rows.pop("default")[4]
            require(default_peak == 0, "Unexpected default bank")
        require(len(rows) == len(BANKS), "Wrong instrument count")
        for bank in BANKS:
            label = phase + "-" + bank
            before, left, right, tail, peak = rows[label]
            if phase == "masked":
                require(peak == 0, "Unexpected bank when masked: " + bank)
                result[bank]["masked_peak"] = peak
                continue
            require(before == tail == 0 and min(left, right) > 1e-6 and 0 < peak < 1, f"Bad note: {label}")
            pcm = work / (label + ".raw")
            require(pcm.stat().st_size == 104 * 256 * 2 * 4, "Short render")
            values = dict(rms=[left, right], peak=peak, pcm_sha256=sha(pcm))
            if phase == "create":
                state = (work / (bank + ".ttl")).read_text()
                require(f'<urn:calf:soundfont> "/package/{BUNDLE}/resources/sf2/{bank}.sf2"' in state,
                        "SoundFont path not saved")
                result[bank] = values
            else:
                require(values == result[bank], f"Note differs after reopening: {bank}")
                result[bank]["reopened_pcm_sha256"] = values["pcm_sha256"]
    require(len({v["pcm_sha256"] for v in result.values()}) == 7, "Indistinguishable banks")
    return result, default_peak


def vinyl(kit, work, exe):
    work.mkdir()

    def levels(mount):
        rows = measurements(sandbox(kit, work, "vinyl", probe=exe, mount=mount)[0])
        require(rows["vinyl-1"][4] == 0, "Expected silence with all layers off")
        return [rows["vinyl" + str(i)][4] for i in range(7)]

    bare = levels(None)
    full = levels("sf2")
    require(min(full) > 1e-6 and max(full + bare) < 1, "Missing or clipped Vinyl sound")
    result = dict(package_only=bare, mounted=full)
    if max(bare) == 0:
        slots = {}
        for bank in BANKS:
            response = levels("sf2/" + bank + ".sf2")
            active = [i for i, peak in enumerate(response) if peak > 1e-6]
            require(len(active) == 1, f"Expected one layer with only {bank}: {response}")
            slot = active[0]
            require(response[slot] == full[slot], f"Unexpected Vinyl peak for {bank}")
            slots[bank] = slot
        require(len(set(slots.values())) == 7, "Duplicate Vinyl mapping")
        result["slots"] = slots
    return result


def session(kit, work):
    work.mkdir()
    preset = work.parent / "preset.lv2"
    preset.mkdir()
    (preset / "manifest.ttl").write_text(f"""@prefix lv2: <http://lv2plug.in/ns/lv2core#> .
@prefix pset: <http://lv2plug.in/ns/ext/presets#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
@prefix state: <http://lv2plug.in/ns/ext/state#> .
<urn:calf-test:hum> a pset:Preset ;
    lv2:appliesTo <{PLUGIN}> ;
    rdfs:label "ProbeHum" ;
    state:state [
        <urn:calf:soundfont> "{SOUND}" ;
        <urn:calf:preset_key_set> "0"
    ] .
""")
    peaks = {}
    for phase in ("create", "reopen", "moved", "alias"):
        out, err = sandbox(kit, work, phase)
        require("COMPLETE " + phase in out.splitlines(), f"{phase} incomplete\n{out[-600:]}\n{err[-900:]}")

        def pair(label):
            line, = [line for line in out.splitlines() if line.startswith(label + " ")]
            _, left, right = line.split()
            return [float(left), float(right)]

        silence = [-math.inf, -math.inf]
        require(pair("BEFORE") == pair("AFTER") == silence, f"{phase} unexpected signal outside note")
        levels = pair("NOTE")
        insert, = re.findall(r"^INSERT (\d+)$", out, re.M)
        if phase == "create":
            xml = ET.parse(work / "Calf/Calf.ardour")
            proc = xml.find(f"Routes/Route[@name='Instrument']/Processor[@id='{insert}']")
            require(proc is not None and proc.get("unique-id") == PLUGIN, "Missing Calf processor")
            lv2 = proc.find("lv2")
            require(lv2 is not None, "Missing LV2 state")
            state_dir = lv2.get("state-dir", "")
            require(re.fullmatch(r"state\d+", state_dir), "Invalid state directory")
            state_path = work / "Calf/plugins" / insert / state_dir / "state.ttl"
            state = state_path.read_text()
            require(f'<urn:calf:soundfont> "{SOUND}"' in state, "Expected saved absolute bank path")
            saved = insert
            fingerprint = sha(work / "Calf/Calf.ardour"), sha(state_path)
        else:
            require(fingerprint == (sha(work / "Calf/Calf.ardour"), sha(state_path)), "Session changed on load")
        require(insert == saved, "Insert identity changed")
        if phase == "moved" and levels == silence:
            require(any(SOUND in line and "Failed to load SoundFont" in line for line in err.splitlines()),
                    "Unexplained relocation failure")
            peaks[phase] = None
        else:
            require(all(-70 < v < 0 for v in levels), f"{phase} missing/clipping: {levels}")
            peaks[phase] = levels
            require(all(abs(a - b) < .1 for a, b in zip(peaks["create"], levels)), "Changed peak on reopen")
    return peaks


def check_package(kit):
    hashes, compiled = inventory(kit)
    with tempfile.TemporaryDirectory(prefix="calf-test-", dir="/tmp") as tmp:
        temp = Path(tmp)
        exe = compile_probe(temp)
        banks, default_peak = instrument(kit, temp / "lv2", exe)
        layers = vinyl(kit, temp / "vinyl", exe)
        peaks = session(kit, temp / "session")
    return dict(schema=1, files=hashes, compiled_soundfonts=compiled, banks=banks, vinyl=layers,
                default_peak=default_peak, session_dbfs=peaks, session_saved_sf2=SOUND,
                portable=min(layers["package_only"]) > 1e-6 and peaks["moved"] is not None)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("package", type=Path)
    parser.add_argument("--json", action="store_true", help="include hashes and separate channel measurements")
    parser.add_argument("--require-portable", action="store_true", help="require working Vinyl and moved session")
    args = parser.parse_args()
    data = check_package(args.package.resolve(strict=True))
    if args.json:
        print(json.dumps(data, ensure_ascii=False, sort_keys=True, indent=2, allow_nan=False))
    else:
        print("Calf Fluidsynth · 7/7 SF2 · PCM совпал после открытия · без банков тишина")
        vinyl = data["vinyl"]
        print("Vinyl без /usr/share/calf · звучат", sum(p > 1e-6 for p in vinyl["package_only"]), "из 7")
        print("Vinyl с пакетными SF2 в /usr/share/calf · 7/7", vinyl.get("slots", ""))
        print("DAW Lab Dummy · Hum.sf2 · пики в dBFS")
        for phase, values in data["session_dbfs"].items():
            print(" ", phase, "тишина" if values is None else " / ".join(f"{p:.2f}" for p in values))
        print("Переносимость ресурсов", "подтверждена" if data["portable"] else "требует исправления")
    if args.require_portable and not data["portable"]:
        return 1
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError, TypeError, RuntimeError, KeyError, sp.SubprocessError, ET.ParseError) as error:
        print(f"Ошибка проверки Calf: {error}", file=sys.stderr)
        sys.exit(2)
