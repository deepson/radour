# SPDX-License-Identifier: GPL-3.0-or-later
"""Compare two private libardour builds on live two-role voice routing."""
import argparse
import ast
import hashlib
import shutil
import struct
import re
import xml.etree.ElementTree as ET
from pathlib import Path
import subprocess
import sys
import tempfile
from contextlib import nullcontext
from statistics import median

here = Path(__file__).resolve().parent
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("tree", type=Path)
parser.add_argument("control", type=Path)
parser.add_argument("candidate", type=Path)
parser.add_argument("--keep", type=Path, help="retain only synthetic files in a NEW temporary directory")
parser.add_argument("--stress", action="store_true", help="repeat live edits, destruction and same-process reload")
args = parser.parse_args()
if args.keep:
    args.keep = args.keep.resolve()
    args.keep.mkdir()
sys.path.insert(0, str(here.parent))
from test_pcm import FRAMES, payload
tree = args.tree.resolve(strict=True)
cache = {}
for line in (tree / "build/c4che/_cache.py").read_text().splitlines():
    key, _, value = line.partition(" = ")
    if key in {"CXX", "CXXFLAGS", "DEFINES", "PREFIX", "LIBDIR"} or key.startswith("INCLUDES_"):
        cache[key] = ast.literal_eval(value)
prefix = Path(cache["PREFIX"])
lib = Path(cache["LIBDIR"]) / "ardour9"

control = args.control.resolve(strict=True)
candidate = args.candidate.resolve(strict=True)
source = tree / "libs/ardour"


def compile_probe(job):
    target = control
    includes = [source, tree / "session_utils", tree / "libs", tree / "build/libs",
                tree / "build/libs/ardour", tree / "build/libs/pbd"]
    includes.extend(d for d in (tree / "libs").iterdir() if d.is_dir())
    for key, paths in cache.items():
        if key.startswith("INCLUDES_"):
            includes.extend(p for p in paths if p)
    common = sorted((tree / "build/session_utils").glob("common.cc.*.o"))[0]
    cxx = cache["CXX"] + cache["CXXFLAGS"] + ["-O2", "-Wno-deprecated-declarations", "-pthread"]
    cxx += ["-D" + d for d in cache["DEFINES"]] + ["-I" + str(p) for p in dict.fromkeys(includes)]
    cxx += [here / "voice.cc", common, "-L" + str(target), "-L" + str(lib), "-Wl,-rpath-link," + str(lib),
            "-l:libardour.so.3", "-lpbd", "-levoral", "-ltemporal", "-lmidipp"]
    cxx += subprocess.check_output(["pkg-config", "--libs", "glibmm-2.4", "giomm-2.4", "libxml-2.0"],
                                   text=True).split()
    exe = job / "probe"
    subprocess.run(cxx + ["-o", exe], cwd=job, check=True)
    (job / "dll/backends").mkdir(parents=True)
    dummy = "backends/libdummy_audiobackend.so"
    (job / "dll" / dummy).symlink_to(lib / dummy)
    (job / "dll/panners").symlink_to(lib / "panners")
    return exe


def run(root, target, snap, period, parent=None, action="export"):
    job = root / (snap + str(period))
    job.mkdir()
    if parent:
        shutil.copytree(parent / "Demo", job / "Demo")
    (job / "out").mkdir()
    library = target / "libardour.so.3"
    env = {"PATH": "/usr/bin:/bin", "LC_ALL": "C", "TZ": "UTC", "LD_LIBRARY_PATH": f"{target}:{lib}",
           "ARDOUR_DLL_PATH": str(tmp / "dll"), "ARDOUR_NO_PATCHFILES": "1",
           "ARDOUR_CONFIG_PATH": str(prefix / "etc/ardour9"), "ARDOUR_DATA_PATH": str(prefix / "share/ardour9")}
    for key in ("HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_DATA_HOME", "XDG_STATE_HOME",
                "XDG_RUNTIME_DIR", "TMPDIR", "LV2_PATH", "LADSPA_PATH", "LXVST_PATH", "VST_PATH", "VST3_PATH"):
        (job / key).mkdir(mode=0o700)
        env[key] = str(job / key)
    (job / "LV2_PATH/a-comp.lv2").symlink_to(lib / "LV2/a-comp.lv2")
    (job / "preset").mkdir()
    env["ARDOUR_EXPORT_FORMATS_PATH"] = str(job / "preset")
    (job / "preset/voice.preset").write_text("""<ExportPreset id="437f117a-5f30-4a43-992e-564d9858d709" name="Voice">
<ExportFormat id="20b4ab09-6452-4cb3-bd66-b921cdbd2942"/>
<ExportFilename><Folder relative="1" path="export"/>
<Field name="label" enabled="0"/><Field name="session" enabled="0"/>
<Field name="snapshot" enabled="0"/><Field name="timespan" enabled="1"/>
<Field name="revision" enabled="0"/><Field name="time" enabled="0"/><Field name="date" enabled="0"/>
</ExportFilename></ExportPreset>""")
    loaded = subprocess.check_output([exe], cwd=job, env=dict(env, LD_TRACE_LOADED_OBJECTS="1"), text=True)
    if f"libardour.so.3 => {library} (" not in loaded:
        raise RuntimeError("Unexpected libardour in voice probe")
    result = subprocess.run([exe, snap, str(FRAMES), str(period), action], env=env, cwd=job, timeout=90 if args.stress else 30, text=True,
                            stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    (job / "probe.log").write_text(result.stdout)
    for line in result.stdout.splitlines():
        if line.startswith("BURST ") and "pad=0 " not in line:
            print(line, flush=True)
    if result.returncode or "[ERROR]" in result.stdout or "[FATAL]" in result.stdout:
        raise RuntimeError(f"probe failed {snap}: {result.returncode}\n{result.stdout}")
    if snap != "Demo" and not re.search(rf"^LIVE {snap} [01]{{2}}$", result.stdout, re.M):
        raise RuntimeError(f"Missing live graph in {snap}")
    return job, result.stdout


def require(ok, message):
    if not ok:
        raise RuntimeError(message)


def xml_state(parent, snap, key, *, complete=False):
    xml = ET.parse(parent / "Demo" / (snap + ".ardour"))
    names = ("Lead/audio_out 1", "Guest/audio_out 1", "Return/audio_in 1",
             "Return/audio_out 1", key, "Master/audio_in 1", "Master/audio_in 2")
    links = {}
    for port in names:
        nodes = xml.findall(f".//Port[@name='{port}']")
        require(len(nodes) == 1, f"missing or duplicate {port}")
        links[port] = [c.get("other") for c in nodes[0].findall("Connection")]
    if complete:
        require(len(xml.findall(".//Port/Connection")) == sum(map(len, links.values())),
                f"connection outside voice graph: {snap}")
    result = ""
    a, b, bus, ret, key, left, right = names
    for src, dst in ((a, left), (b, bus), (a, key), (ret, right)):
        for end, other in [(src, dst), (dst, src)]:
            if other in links[end]:
                links[end].remove(other)
                result += "1"
            else:
                result += "0"
    require(result[:4] == "1111" and not any(links.values()), f"changed fixed path: {result}, {links}")
    return result[4:]


def timing(text, period):
    rows = {}
    for line in text.splitlines():
        if line.startswith("BURST "):
            label = line.split()[1]
            data = dict(item.split("=") for item in line.split()[2:])
            require(data["edits"] == "128" and data["pad"] == "0", "unequal edit batches")
            rows.setdefault(label, []).append(data)
    for label in ("base", "raw", "listeners", "subscribed", "after"):
        samples = rows[label]
        require(len(samples) == 3, "missing timing samples")
        values = {k: median(int(s[k]) for s in samples) for k in ("slots", "edit_us", "wait_us", "dispatch_us", "resume_us")}
        require(sum(int(s["first_keys"]) < 64 for s in samples) >= 2, "missed dispatch interval")
        print("MEDIAN", period, label, values, flush=True)


def live(name, text):
    return re.search(rf"^LIVE {name} ([01]{{2}})$", text, re.M)[1]


def check_pcm(period, dry, ducked, muted):
    dry, ducked, muted = [struct.unpack(f"<{2*FRAMES}f", data) for data in (dry, ducked, muted)]
    require(dry[::2] == ducked[::2] == muted[::2], "Lead channel changed")
    require(not any(muted[1::2]), "disconnected return audible")
    for i in range(FRAMES):
        active = 2048 <= i < FRAMES - 2048
        lead = (0.5 if i % 104 < 52 else -0.5) if 24000 <= i < 72000 else 0
        guest = (0.125 if i % 62 < 31 else -0.125) if active else 0
        require(dry[2*i] == lead and dry[2*i+1] == guest, f"dry signal at {i}")
    peak = max(abs(x) for x in ducked[90001:110000:2])
    changed = [i for i in range(FRAMES) if dry[2*i+1] != ducked[2*i+1]]
    require(0 < peak < 0.06 and changed == list(range(24000, 80528)), "ACE key or release")
    print(f"ACE block={period} guest=0.125 ducked={peak:.9f} released=0.125", flush=True)


def session(target, variant):
    root = tmp / variant
    root.mkdir()
    print(variant, target, sha(target / "libardour.so.3"), flush=True)
    seed, log = run(root, target, "Demo", 4096)
    key = re.search(r"^KEY (.+)$", log, re.M)[1]
    for period in (512, 64):
        _, bench = run(root, target, "On", period, seed, "measure")
        require(live("On", bench) == "11", "bench graph")
        timing(bench, period)
    restored, output = run(root, target, "Off", 4096, seed, "restore")
    require(live("Off", output) == "00", "restore start")
    graph = {"NoKey": "01", "On": "11", "Off": "00", "RapidOn": "11", "RapidOff": "00", "Recalled": "11"}
    reference = {}
    for snap, intent in graph.items():
        parent = restored if snap == "Recalled" else seed
        xml = xml_state(parent, snap, key)
        expected = intent
        if variant == "control" and snap in ("RapidOn", "RapidOff", "Recalled"):
            expected = "00" if intent == "11" else "11"
        require(xml == expected[0] * 2 + expected[1] * 2, f"{variant}/{snap} intent={intent} xml={xml}")
        for period in (256, 131):
            job, result = run(root, target, snap, period, parent)
            state = live(snap, result)
            require(state == expected, f"{variant}/{snap} restored {state}")
            pcm = payload(job / "out/Result.wav", "float")
            if snap in ("NoKey", "On", "Off"):
                reference[period, state] = pcm
            require(pcm == reference[period, state], f"PCM mismatch at {variant}/{snap}/{period}")
            print(f"{snap} block={period} intended={intent} xml={xml} restored={state} "
                  f"PCM={hashlib.sha256(pcm).hexdigest()[:16]}", flush=True)
    for period in (256, 131):
        check_pcm(period, *(reference[period, k] for k in ("01", "11", "00")))
    for state in ("01", "11", "00"):
        require(reference[256, state] == reference[131, state], f"period-dependent PCM for {state}")
    return reference


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def fingerprints():
    return [sha(p) for p in (control / "libardour.so.3", candidate / "libardour.so.3",
            lib / "LV2/a-comp.lv2/a-comp.so", lib / "backends/libdummy_audiobackend.so")]


def stress_session(target, variant):
    negative = variant == "control"
    root = tmp / variant
    root.mkdir()
    print(variant, sha(target / "libardour.so.3"), flush=True)
    job, text = run(root, target, "Demo", 2048, action="negative" if negative else "stress")
    count = 4 if negative else 16
    require(len(re.findall(r"^OPEN Edit", text, re.M)) == count, "incomplete sequence")
    require(len(re.findall(r"^CLOSE Edit", text, re.M)) == count, "missing close")
    key = re.search(r"^KEY (.+)$", text, re.M)[1]
    cases = set()
    for i in range(count):
        intent = ("00", "11", "01", "10")[(i + i // 4) % 4]
        overlap, stop = bool(i & 1), bool(i & 2)
        cases.add((intent, overlap, stop))
        expected = intent.translate(str.maketrans("01", "10")) if negative and overlap else intent
        total = 2 * (8 + 4 * (i % 5)) + 2
        close = (f"CLOSE Edit{i} want={intent} phase={total-1 if overlap else 0}/{total} "
                 f"pad={1536 if overlap else 0} stop={int(stop)}")
        require(close in text.splitlines(), f"wrong close phase: {close}")
        if stop and not negative:
            require(f"STOP Edit{i} queue=0" in text.splitlines(), f"pending queue after {i}")
        opened = re.search(rf"^OPEN Edit{i} initial=([01]{{2}}) warm=([01]{{2}}) key=(.+)$", text, re.M)
        require(opened and opened[1] == opened[2] == expected, f"reload {i}")
        saved = xml_state(job, f"Edit{i}", key, complete=True)
        key = opened[3]
        first = xml_state(job, f"First{i}", key, complete=True)
        readback = xml_state(job, f"Readback{i}", key, complete=True)
        require(saved == first == readback == expected[0] * 2 + expected[1] * 2,
                f"XML {i}: {saved}/{first}/{readback}")
        print(f"{close} xml={saved} opened={expected} first={first} readback={readback}", flush=True)
    require(len(cases) == count, "duplicate case")
    if negative:
        return
    # Fresh processes must also hear the last four states, including a key
    # which remains connected while the return is absent.
    def render(snap, bits):
        output, log = run(root, target, snap, 131, job)
        require(live(snap, log) == bits, f"cold reload {snap}")
        pcm = payload(output / "out/Result.wav", "float")
        print(f"COLD {snap} graph={bits} PCM={hashlib.sha256(pcm).hexdigest()[:16]}", flush=True)
        return pcm

    dry, ducked = render("NoKey", "01"), render("On", "11")
    silence = bytearray(dry)
    for frame in range(FRAMES):
        struct.pack_into("<f", silence, 8 * frame + 4, 0)
    check_pcm(131, dry, ducked, silence)
    for snap, bits, reference in [("Edit12", "10", silence), ("Edit13", "00", silence),
                                  ("Edit14", "11", ducked), ("Edit15", "01", dry)]:
        require(render(snap, bits) == reference, f"cold PCM mismatch {snap}")


before = fingerprints()
require(before[0] != before[1], "control and v2 must differ")
with (nullcontext(args.keep) if args.keep else tempfile.TemporaryDirectory(prefix="voice-ab-")) as path:
    tmp = Path(path)
    exe = compile_probe(tmp)
    if args.stress:
        stress_session(candidate, "candidate")
        stress_session(control, "control")
    else:
        a = session(control, "control")
        b = session(candidate, "candidate")
        require(a == b, "stable PCM differs between builds")
require(before == fingerprints(), "native inputs changed")
if args.stress:
    print("PASS 16 v2 cycles and 4 controls, 60 XML states, live graphs, stopped queues and 6 exports")
else:
    print("PASS expected control failures, all candidate connections and 24 exports")
