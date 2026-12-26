#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Exercise the installed two-voice project wizard and actual offline exports."""
import argparse
from array import array
import hashlib
import json
import math
from pathlib import Path
import resource
import runpy
import shutil
import struct
import subprocess
import tempfile
import wave
import xml.etree.ElementTree as ET

HERE = Path(__file__).resolve().parent
pcm = runpy.run_path(str(HERE.parent / "test_template.py"))
gen = pcm["generator"]
require = gen["require"]
RATE, FRAMES, PRESET = pcm["RATE"], pcm["FRAMES"], pcm["PRESET"]
PAYLOAD = "share/dawlab/new-project"
ROLES = ('Ёж [A].+? (1) & <М>', r'Ян | дубль $^\{Б}')
FIRST, SECOND, BOTH = (0.20, 0.80), (1.30, 1.90), (2.45, 3.10)


def dialogue(a, b, extra):
    return f"""[Script Info]
Title: 51
[Events]
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
Dialogue: 0,0:00:00.20,0:00:00.80,Default,{a},0,0,0,,Ника
Dialogue: 0,0:00:01.30,0:00:01.90,Default,{b},0,0,0,,Ян
Dialogue: 0,0:00:02.45,0:00:03.10,Default,{a},0,0,0,,Раз, два.
Dialogue: 1,0:00:02.45,0:00:03.10,Default,{b},0,0,0,,Вместе!
Dialogue: 0,0:00:03.50,0:00:03.90,Default,{extra},0,0,0,,Только журнал
""".encode()


def invoke(box, work, phase, command, overlay=None, fails=False):
    root, args = gen["sandbox"](box, work, phase)
    args += ["--ro-bind", "/usr/bin/python3", "/usr/bin/python3"]
    if overlay:
        for path in overlay.glob("*.py"):
            args += ["--ro-bind", str(path), f"{root}/{PAYLOAD}/{path.name}"]
    args += ["--ro-bind", str(HERE / "audio.lua"), "/qa.lua"]
    result = subprocess.run(args + ["--"] + command(root), stdin=subprocess.DEVNULL,
                            capture_output=True, encoding="utf-8", errors="replace",
                            env={"PATH": "/usr/bin:/bin"}, timeout=90)
    require((result.returncode != 0) == fails,
            f"{phase} exit {result.returncode}\n{result.stdout[-1400:]}\n{result.stderr[-1400:]}")
    return result.stderr if fails else result.stdout


def project(box, work, raw, roles, name="DubLab", overlay=None, fails=False):
    source = work / "Текст & Диалог.ass"
    source.write_bytes(raw)

    def cli(root):
        return [root + "/bin/dawlab-new-project", "--cli", "--folder", "/work", "--name", name,
                "--subtitles", f"/work/{source.name}", "--roles", *roles, "--lead-ms", "1750",
                "--modes", "region", "placeholder"]

    try:
        message = invoke(box, work, "wizard", cli, overlay, fails)
    finally:
        require(source.read_bytes() == raw, "wizard rewrote ASS")
        source.unlink()  # only this disposable synthetic file
    if fails:
        require("Такое имя уже занято" in message, message)
    return work / name / (name + ".ardour")


def preview(box, work, raw, overlay=None):
    source = work / "preview.ass"
    source.write_bytes(raw)
    code = """import json,sys
from pathlib import Path
sys.path.insert(0,sys.argv[1])
import new_project
print(json.dumps(new_project.parse(Path('/work/preview.ass'), None)[2]))
"""
    out = invoke(box, work, "preview",
                 lambda r: ["python3", "-IB", "-c", code, f"{r}/{PAYLOAD}"], overlay)
    report = json.loads(out)
    # Mirror window.finish() without importing GTK or opening a display.
    return list(dict.fromkeys(row[2] for row in report["head"] if row[2]))


def render(box, work, name):
    print("Dummy:", name, flush=True)
    out = invoke(box, work, name,
                 lambda r: [r + "/bin/ardour9-lua", "--", "/qa.lua", name, str(FRAMES), PRESET])
    require(f"COMPLETE|{name}" in out.splitlines(), f"unfinished {name}")
    mapped = {row[4:] for row in out.splitlines() if row.startswith("MAP|")}
    lib = f"/opt/Студия {name}/lib/ardour9"
    require(not any("/lv2/" in p.lower() and not p.startswith(lib + "/LV2/") for p in mapped),
            f"{name}: unexpected LV2 module")
    for relative in ("luasession", "backends/libdummy_audiobackend.so",
                     "LV2/a-comp.lv2/a-comp.so", "LV2/a-eq.lv2/a-eq.so", "LV2/a-reverb.lv2/a-reverb.so"):
        require(f"{lib}/{relative}" in mapped, f"{name}: missing {relative}")
    return array("f", pcm["samples"](work, name))


def stimulus(work):
    pcm["add_tones"](work)
    for i, (window, hz) in enumerate(((FIRST, 431), (SECOND, 619))):
        first, end, together, stop = (round(t * RATE) for t in (*window, *BOTH))
        values = [round(8192 * math.sin(math.tau * hz * j / RATE))
                  if first <= j < end or together <= j < stop
                  else 0 for j in range(FRAMES)]
        path = work / f"DubLab/interchange/DubLab/audiofiles/tone{i}.wav"
        with wave.open(str(path), "wb") as stream:
            stream.setparams((1, 2, RATE, FRAMES, "NONE", "not compressed"))
            stream.writeframes(struct.pack(f"<{FRAMES}h", *values))


def prepare(box, root):
    seed = root / "seed"
    seed.mkdir()
    raw = dialogue(*ROLES, "Фон")
    path = project(box, seed, raw, (ROLES[0].lower(), ROLES[1]))
    data = path.read_bytes()
    gen["verify_xml"](data)
    project(box, seed, raw, ROLES, fails=True)
    require(path.read_bytes() == data, "collision changed original")
    check_cues(box, data, raw, [[0, 2], [1, 3]])
    work = root / "scratch"
    shutil.copytree(seed, work)
    stimulus(work)
    return work, path, data, raw


def check_cues(box, data, raw, indices=None):
    original, settings, report = gen["inspect_subtitles"](box, data)
    require(original == raw and report["total"] == 5, "lost embedded document")
    require(settings[0]["source"] == "Текст & Диалог.ass", "unexpected source path")
    require(all(t["lead-ms"] == "1750" for t in settings), "wrong lead")
    require([(t["visible"], t["lane"]) for t in settings[1:]] == [("1", "0"), ("1", "1")],
            "display modes changed")
    if indices is not None:
        require(report["indices"] == indices, f"role mismatch {report['indices']}")
    return report["indices"]


def role_cases(box, root, overlay=None):
    work = root / ("patched" if overlay else "stock")
    work.mkdir()
    issues = []
    # A third, genuine actor equals the first 80 characters of the long one.
    short = "Проводница " + "А" * 69
    names = (short + " (шёпот)", "Ян")
    raw = dialogue(*names, short)
    offered = preview(box, work, raw, overlay)
    require(len(offered) == 2, "wrong number of proposed names")
    path = project(box, work, raw, offered, "Проверка длинной роли", overlay)
    ids = check_cues(box, path.read_bytes(), raw)
    print(f"preview: {len(names[0])} -> {len(offered[0])} characters, assigned {ids}")
    if ids != [[0, 2], [1, 3]] or offered != list(names):
        issues.append("long ASS name mapped to the wrong role")

    for label, space in (("NBSP", "\u00a0"), ("NNBSP", "\u202f")):
        names = ("Дядя" + space + "Ваня", "Ёж")
        raw = dialogue(*names, "Дядя Ваня")
        offered = preview(box, work, raw, overlay)
        require(offered == list(names), "non-breaking space altered by preview")
        try:
            path = project(box, work, raw, offered, label, overlay)
        except RuntimeError as err:
            if "Укажите обе роли так" not in str(err) or (work / label).exists():
                raise
            issues.append(label + " refused")
            print(f"{label}: preview accepted but CLI refused")
        else:
            check_cues(box, path.read_bytes(), raw, [[0, 2], [1, 3]])
            print(f"{label}: accepted and distinct from plain space")

    # The patch must not make a control character acceptable.
    invalid = ("А\tБ", "В")
    try:
        project(box, work, dialogue(*invalid, "Ян"), invalid, "Control", overlay)
    except RuntimeError as err:
        require("Укажите обе роли так" in str(err) and not (work / "Control").exists(), str(err))
    else:
        raise RuntimeError("accepted tab in a role")
    return issues


def patch_copy(box, root):
    # Apply only inside a new private tree. Overlay these three files read-only.
    base = root / "copy"
    files = base / "tools/lab/dub_template"
    files.mkdir(parents=True)
    for name in ("cue_reader.py", "new_project.py", "generate.py"):
        shutil.copyfile(box / PAYLOAD / name, files / name)
    subprocess.run(["git", "-C", base, "apply", HERE / "role-keys.patch"], check=True,
                   env={"PATH": "/usr/bin:/bin", "HOME": str(root)}, timeout=10)
    return files


def layout(data, automated=False):
    xml = ET.fromstring(data)
    routes = sorted((r.attrib["name"], r.attrib["id"], r.get("audio-playlist"))
                    for r in xml.findall("Routes/Route"))
    sources = sorted(tuple(s.attrib[k] for k in ("name", "id", "channel", "gain"))
                     for s in xml.findall("Sources/Source"))
    fields = ("id", "channels", "start", "length", "scale-amplitude", "muted", "source-0", "source-1")
    regions = sorted((p.attrib["id"], tuple(r.get(k) for k in fields))
                     for p in xml.findall("Playlists/Playlist") for r in p.findall("Region"))
    require(len(sources) == 4 and len(regions) == 3, "missing or duplicated media")
    gain = xml.find("Routes/Route[@name='Голоса']/Processor[@type='amp']/Automation/"
                    "AutomationList[@automation-id='gain']")
    require(gain.get("state") == ("Play" if automated else "Off"), "wrong automation state")
    require(len(gain.findtext("events", "").split()) == (12 if automated else 0), "gain data")
    # Reuse the empty-template graph validator on an in-memory projection only.
    xml.find("Sources").clear()
    for parent in xml.iter():
        for region in parent.findall("Region"):
            parent.remove(region)
    gen["verify_xml"](ET.tostring(xml, encoding="utf-8"))
    subtitles = xml.find("Extra/DAWLabSubtitles")
    return routes, sources, regions, subtitles.attrib, [t.attrib for t in subtitles.findall("Track")]


def analyze(v):
    for before, after in (("full", "again"), ("auto", "reload")):
        require(v[before].tobytes() == v[after].tobytes(), f"PCM changed after reopening {before}")
        print(f"{before} PCM SHA-256 {hashlib.sha256(v[before]).hexdigest()} (identical after reload)")
    for total, a, b in (("full", "wet", "duck"), ("dry", "nika", "yan")):
        error = max(abs(x - y - z) for x, y, z in zip(v[total], v[a], v[b]))
        require(error < 1e-6, f"unexpected paths in {total}: {error}")
        print(f"{total}: peak {max(map(abs, v[total])):.6f}, sum error {error:.3g}")

    for role, hz, window in (("nika", 431, FIRST), ("yan", 619, SECOND)):
        error = 0
        for i in range(FRAMES):
            expected = 0
            if window[0] <= i / RATE < window[1] or BOTH[0] <= i / RATE < BOTH[1]:
                expected = round(8192 * math.sin(math.tau * hz * i / RATE)) / 32768 * 10 ** (-3 / 20)
            error = max(error, abs(expected - v[role][2 * i]), abs(expected - v[role][2 * i + 1]))
        require(error < 1e-6, f"{role} direct signal: {error}")
        print(f"{role}: direct error {error:.3g}")

    for (start, end), scale in zip((FIRST, SECOND, BOTH), (0.5, 0.25, 1.0)):
        error = max(abs(v["auto"][i] - scale * v["dry"][i])
                    for i in range(2 * round(start * RATE), 2 * round(end * RATE)))
        require(error < 1e-5, f"gain automation {scale}: {error}")
        print(f"gain {scale}: peak error {error:.3g}")

    rms = pcm["rms"]
    for ch, hz in enumerate((167, 251)):
        expected = (round(2048 * math.sin(math.tau * hz * i / RATE)) / 32768 for i in range(FRAMES))
        error = max(abs(x - y) for x, y in zip(expected, v["bed"][ch::2]))
        require(error < 1e-6, f"M&E key off: {error}")
        tails = [rms(v["wet"], t + 0.06, t + 0.18, ch) for _, t in (FIRST, SECOND, BOTH)]
        late = rms(v["wet"], 3.8, 3.92, ch)
        require(min(tails) > 0.0005 and late < 0.0001, f"room response {tails}, {late}")
        print(f"{'LR'[ch]}: M&E error {error:.3g}, room RMS", *(f"{x:.7f}" for x in tails + [late]))
        for mix, target in (("duck", [0, -9.1, -9.1, -12.09, -0.51]),
                            ("onekey", [0, -9.1, -0.30, -9.1, -0.39])):
            db = [20 * math.log10(rms(v[mix], t, t + .12, ch) / rms(v["bed"], t, t + .12, ch))
                  for t in (.03, .52, 1.56, 2.7, 3.8)]
            require(abs(db[0]) < .01 and all(abs(x - y) < .4 for x, y in zip(db, target)),
                    f"unexpected sidechain response {mix} {db}")
            print(f"{mix} dB", *(f"{x:.4f}" for x in db))


def exercise_audio(box, root):
    work, path, data, raw = prepare(box, root)
    session = work / "DubLab/DubLab.ardour"
    expected = layout(session.read_bytes())
    original_uuid = ET.fromstring(data).attrib["uuid"]

    def hashes():
        folder = work / "DubLab/interchange/DubLab/audiofiles"
        return {p.name: hashlib.sha256(p.read_bytes()).digest() for p in folder.iterdir()}

    inputs = hashes()
    require(len(inputs) == 3, "expected three WAVs")
    phases = "full again auto reload nika yan dry wet bed duck onekey".split()
    captures = {name: render(box, work, name) for name in phases}
    require(path.read_bytes() == data and hashes() == inputs, "changed seed project or media")
    require(ET.parse(session).getroot().get("uuid") == original_uuid, "project UUID changed")
    for p in (session, session.with_name("QA.ardour")):
        saved = p.read_bytes()
        require(layout(saved, p.stem == "QA") == expected, f"changed layout {p.name}")
        check_cues(box, saved, raw, [[0, 2], [1, 3]])
    analyze(captures)
    print("PASS audio, project integrity and isolated Dummy")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--box", required=True, type=Path)
    parser.add_argument("--verify-patch", action="store_true",
                        help="also test role-keys.patch in a private copy, judge role cases on that copy")
    args = parser.parse_args()
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    box = args.box.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="voices-qa9-", dir="/tmp") as tmp:
        root = Path(tmp)
        exercise_audio(box, root)
        issues = role_cases(box, root)
        print("Stock roles:", ", ".join(issues) or "PASS", flush=True)
        if args.verify_patch:
            issues = role_cases(box, root, patch_copy(box, root))
            print("Patched roles:", ", ".join(issues) or "PASS")
        if issues:
            raise SystemExit("FAIL: " + ", ".join(issues))


if __name__ == "__main__":
    main()
