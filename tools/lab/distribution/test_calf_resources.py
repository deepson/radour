#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Compare stock and rebuilt Calf inside the disposable samples-6 bwrap host."""
import argparse
import json
import math
from pathlib import Path
import re
import shutil
import subprocess as sp
import sys
import tempfile
import xml.etree.ElementTree as ET

HERE = Path(__file__).resolve()
sys.path.insert(0, str(HERE.parent))
import calf_resources as build
import test_calf_instruments as host
from calf_resources import require, sha


class Candidate:
    """Supply only the candidate bundle to host.sandbox. Keep the actual DAW and Dummy."""

    def __init__(self, kit, bundle):
        self.kit, self.bundle = kit, bundle

    def __truediv__(self, path):
        return self.bundle if path == host.BUNDLE else self.kit / path


def verify(kit, stage):
    stock, uris = build.inventory(kit)
    report = json.loads((stage / "calf-resources.json").read_text())
    bundle = stage / build.STAGE
    files = build.files(bundle)
    require(report["files"] == files and report["source"] == build.files(stage / "source"), "Stage changed")
    require(report["original_sha256"] == build.ORIGINAL and report["plugins"] == uris, "Wrong parent")
    require((files | {"calf.so": stock["calf.so"]}) == stock, "Unrelated changes")
    require(files["calf.so"] != stock["calf.so"], "Stock DSP")
    require(report["source"]["calf-0.90.9.tar.gz"]["sha256"] == build.ARCHIVE, "Wrong archive")
    for path in (build.HERE, build.PATCH):
        require(report["source"][path.name]["sha256"] == sha(path), "Different build recipe")
    require(b"/usr/share/calf" not in (bundle / "calf.so").read_bytes(), "Static Calf path")
    return Candidate(kit, bundle), uris


def descriptors(tmp, candidate, expected):
    probe = tmp / "descriptors"
    sp.run(["g++", "-std=c++17", "-Wall", "-Wextra", "-Werror", HERE.with_suffix(".cc"),
            "-o", probe, "-ldl"], check=True, timeout=60,
           env={"HOME": str(tmp), "TMPDIR": str(tmp), "PATH": "/usr/bin:/bin", "LC_ALL": "C"})
    work = tmp / "symbols"
    work.mkdir()
    for phase, package in (("stock", candidate.kit), ("candidate", candidate)):
        output, _ = host.sandbox(package, work, phase, probe=probe)
        require(sorted(s for s in output.splitlines() if s.startswith("http://")) == expected,
                "LV2 descriptor mismatch")


def vinyl(tmp, candidate, probe):
    work = tmp / "layers"
    work.mkdir()

    def peaks(package):
        rows = host.measurements(host.sandbox(package, work, "vinyl", probe=probe)[0])
        require(rows["vinyl-1"][-1] == 0, "Vinyl signal when disabled")
        return [rows["vinyl" + str(i)][-1] for i in range(7)]

    stock = peaks(candidate.kit)
    fixed = peaks(candidate)
    require(max(stock) == 0 and min(fixed) > 1e-6 and max(fixed) < 1, "Vinyl control failed")
    # Prove the slot mapping without overlaying anything on /usr/share.
    partial = tmp / "subset/calf.lv2"
    partial.mkdir(parents=True)
    for name in ("manifest.ttl", "Vinyl.ttl", "calf.so"):
        shutil.copyfile(candidate.bundle / name, partial / name)
    folder = partial / "resources/sf2"
    folder.mkdir(parents=True)
    for i, bank in enumerate(build.BANKS):
        path = folder / (bank + ".sf2")
        shutil.copyfile(candidate.bundle / "resources/sf2" / path.name, path)
        levels = peaks(Candidate(candidate.kit, partial))
        require(levels == [fixed[j] if j == i else 0 for j in range(7)], f"Wrong Vinyl layer: {bank}")
        path.unlink()
    return dict(stock=stock, candidate=dict(zip(build.BANKS, fixed)))


def instruments(tmp, candidate, probe):
    baseline, _ = host.instrument(candidate.kit, tmp / "reference", probe)
    work = tmp / "instruments"
    work.mkdir()

    def play(phase):
        rows = host.measurements(host.sandbox(candidate, work, phase, probe=probe)[0])
        if phase == "create":
            require(rows.pop("default")[-1] == 0, "Unexpected default bank")
        return {b: rows[phase + "-" + b][-1] for b in build.BANKS}

    for phase in ("create", "reopen", "masked"):
        levels = play(phase)
        for bank, ref in baseline.items():
            state = (work / (bank + ".ttl")).read_text()
            require(f'<urn:calf:soundfont> "{build.TOKEN}{bank}.sf2"' in state and "/package/" not in state,
                    f"Absolute or invalid state: {bank}")
            if phase == "masked":
                require(levels[bank] == 0, f"Unexpected sound without {bank}")
            else:
                pcm = work / (phase + "-" + bank + ".raw")
                require(sha(pcm) == ref["pcm_sha256"], f"Different {bank} samples: {phase}")

    # An external file with the same basename is still the user's choice.
    # Place Motor data in an unrelated Hum.sf2 and use a missing namesake too.
    external = work / "Hum.sf2"
    shutil.copyfile(candidate.bundle / "resources/sf2/Motor.sf2", external)
    old = work / host.BUNDLE / "resources/sf2/Hum.sf2"
    old.parent.mkdir(parents=True)
    shutil.copyfile(external, old)
    state = work / "Hum.ttl"
    original = state.read_text()
    for path, target in (("/work/Hum.sf2", "Motor"), ("/missing/Hum.sf2", None),
                         ("/old/" + host.BUNDLE + "/resources/sf2/Hum.sf2", "Hum"),
                         ("/work/" + host.BUNDLE + "/resources/sf2/Hum.sf2", "Motor"),
                         (build.TOKEN + "../Hum.sf2", None)):
        state.write_text(original.replace(build.TOKEN + "Hum.sf2", path))
        peak = play("reopen")["Hum"]
        if target:
            require(sha(work / "reopen-Hum.raw") == baseline[target]["pcm_sha256"], f"Wrong file: {path}")
        else:
            require(peak == 0, f"Unexpected fallback: {path}")
    return {k: v["pcm_sha256"] for k, v in baseline.items()}


def session(tmp, candidate, legacy):
    root = tmp / ("legacy" if legacy else "new")
    work = root / "session"
    work.mkdir(parents=True)
    preset = root / "preset.lv2"
    preset.mkdir()
    (preset / "manifest.ttl").write_text(f"""@prefix lv2: <http://lv2plug.in/ns/lv2core#> .
@prefix pset: <http://lv2plug.in/ns/ext/presets#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
@prefix state: <http://lv2plug.in/ns/ext/state#> .
<urn:calf-test:hum> a pset:Preset ;
    lv2:appliesTo <{host.PLUGIN}> ;
    rdfs:label "ProbeHum" ;
    state:state [ <urn:calf:soundfont> "{host.SOUND}" ; <urn:calf:preset_key_set> "0" ] .
""")
    peaks = {}
    saved = host.SOUND if legacy else build.TOKEN + "Hum.sf2"
    for phase in ("create", "reopen", "moved"):
        package = candidate.kit if legacy and phase == "create" else candidate
        out, err = host.sandbox(package, work, phase)
        require("COMPLETE " + phase in out.splitlines(), f"Session failed: {phase}\n{out[-400:]}\n{err[-800:]}")
        require("Failed to load SoundFont" not in err, "Missing SoundFont")
        for marker in ("BEFORE", "NOTE", "AFTER"):
            line, = [s for s in out.splitlines() if s.startswith(marker + " ")]
            _, left, right = line.split()
            pair = [float(left), float(right)]
            if marker == "NOTE":
                require(all(-70 < x < 0 for x in pair), f"Invalid session peak: {line}")
                peaks[phase] = pair
                require(all(abs(a - b) < 0.1 for a, b in zip(pair, peaks["create"])), "Peak changed")
            else:
                require(pair == [-math.inf, -math.inf], "Signal outside note")
        insert, = re.findall(r"^INSERT (\d+)$", out, re.M)
        xml = work / "Calf/Calf.ardour"
        if phase == "create":
            processor = ET.parse(xml).find(f"Routes/Route[@name='Instrument']/Processor[@id='{insert}']")
            require(processor is not None and processor.get("unique-id") == host.PLUGIN, "Missing Calf insert")
            lv2 = processor.find("lv2")
            require(lv2 is not None and re.fullmatch(r"state\d+", lv2.get("state-dir", "")), "Missing LV2 state")
            state = work / "Calf/plugins" / insert / lv2.get("state-dir") / "state.ttl"
            require(f'<urn:calf:soundfont> "{saved}"' in state.read_text(), "Unexpected saved bank")
            initial = insert, sha(xml), sha(state)
        else:
            require(initial == (insert, sha(xml), sha(state)), "Session changed")
    return dict(soundfont=saved, dbfs=peaks)


def check(kit, stage):
    candidate, uris = verify(kit, stage)
    with tempfile.TemporaryDirectory(prefix="calf-resources-test-", dir="/tmp") as work:
        tmp = Path(work)
        descriptors(tmp, candidate, uris)
        probe = host.compile_probe(tmp)
        layers = vinyl(tmp, candidate, probe)
        pcm = instruments(tmp, candidate, probe)
        new = session(tmp, candidate, False)
        legacy = session(tmp, candidate, True)
    require(build.inventory(kit)[1] == uris, "Original changed")
    return dict(schema=1, original=build.ORIGINAL, candidate=sha(candidate.bundle / "calf.so"),
                descriptors=len(uris), instantiated=len(uris), vinyl=layers, pcm_sha256=pcm, new_session=new, legacy_session=legacy,
                resources=["presets.xml", "gui/fluidsynth.xml", "gui/vinyl.xml"])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("package", type=Path)
    parser.add_argument("stage", type=Path)
    args = parser.parse_args()
    result = check(args.package.resolve(strict=True), args.stage.resolve(strict=True))
    print(json.dumps(result, indent=2, sort_keys=True, allow_nan=False))


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, RuntimeError, KeyError, TypeError, sp.SubprocessError, ET.ParseError) as error:
        print(f"Ошибка проверки Calf: {error}", file=sys.stderr)
        sys.exit(2)
