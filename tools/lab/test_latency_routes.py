# SPDX-License-Identifier: GPL-3.0-or-later
"""Read an existing Waf tree and its installation. Build only the test and its LV2 probe."""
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

from test_pcm import FRAMES, payload

# Multipliers for Master L (Dry + Wet) and R (Wet). Control changes
# polarity but retains 37 frames of delay. Deactivation removes the insert.
GAINS = {
    "On": (0, -1), "Bypass": (2, 1), "Off": (2, 1),
    "Unplugged": (1, 0), "UnpluggedBypass": (1, 0), "UnpluggedOff": (1, 0), "Isolated": (1, 0),
}
DEFAULT_MODES = list(GAINS)
GAINS.update({
    "Reconnected": (0, -1), "ChainOn": (1, -1), "ChainOpen": (0, -1), "ChainOff": (0, -1),
})
# Each live reconnect starts from a verified open snapshot. Reconnected
# exercises the separate case of saving and loading a restored connection.
RECONNECT = {
    "Reconnect": ("Unplugged", "On"), "ReconnectBypass": ("UnpluggedBypass", "Bypass"),
    "ReconnectOff": ("UnpluggedOff", "Off"), "ChainReconnect": ("ChainOpen", "ChainOn"),
}
for name, (_, connected) in RECONNECT.items():
    GAINS[name] = GAINS[connected]

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("tree", type=Path, help="configured source tree matching the Waf install")
parser.add_argument("--package", type=Path, help="use a DAW-Lab-Linux release with its revision in the local tree")
parser.add_argument("--blocks", type=int, nargs="+", default=[32, 131, 256, 1024])
parser.add_argument("--modes", choices=list(GAINS), nargs="+", default=DEFAULT_MODES)
parser.add_argument("--scenario", choices=["cli", "step", "capture", "refresh"], nargs="+", default=["cli"],
                    help="normal CLI startup or a controlled latency update before export")
parser.add_argument("--immediate-save", action="store_true",
                    help="diagnose the extra snapshots without a Dummy cycle barrier before saving")
parser.add_argument("--check-convergence", action="store_true",
                    help="also fail if the first latency update or the export has inconsistent route delays")
parser.add_argument("--step", type=int, default=0, help="signed change to Dummy playback latency in diagnostic scenarios")
args = parser.parse_args()
extended = any(m.startswith("Chain") or m == "Reconnected" for m in args.modes)
if args.immediate_save and not extended:
    parser.error("--immediate-save requires a Chain mode or Reconnected")
if (not -1024 <= args.step <= 1024 or ("step" in args.scenario and not args.step)
        or (args.step and "cli" in args.scenario)):
    parser.error("use a nonzero --step within -1024..1024 for step and only in diagnostic scenarios")
if len(set(args.scenario)) != len(args.scenario):
    parser.error("duplicate scenario")
if any(not 1 <= b <= 8192 for b in args.blocks):
    parser.error("Dummy requires a period within 1..8192")
if len(set(args.blocks)) != len(args.blocks) or len(set(args.modes)) != len(args.modes):
    parser.error("duplicate block or mode")

here = Path(__file__).resolve().parent
tree = args.tree.resolve(strict=True)
build = tree / "build"
cache = {}
for line in (build / "c4che/_cache.py").read_text().splitlines():
    key, _, value = line.partition(" = ")
    if key in {"CXX", "CC", "CXXFLAGS", "DEFINES", "PREFIX", "LIBDIR"} or key.startswith("INCLUDES_"):
        cache[key] = ast.literal_eval(value)
if args.package:
    prefix = args.package.resolve(strict=True)
    lib = prefix / "lib/ardour9"
else:
    prefix = Path(cache["PREFIX"])
    lib = Path(cache["LIBDIR"]) / "ardour9"

reference = [lib / "libardour.so.3",
             prefix / "share/ardour9/export/BWAV 32float Export.format",
             lib / "backends/libdummy_audiobackend.so"]
if not args.package:
    # Waf assigns a numeric suffix per utility built from the same common.cc.
    objects = sorted((build / "session_utils").glob("common.cc.*.o"))
    if not objects:
        raise SystemExit("Missing session_utils/common.cc.*.o in the supplied build")
    reference.append(objects[0])


def fingerprint():
    return {path.name: hashlib.sha256(path.read_bytes()).hexdigest() for path in reference}


includes = ["session_utils", "libs", "build/libs", "build/libs/ardour", "build/libs/pbd"]
includes.extend(str(d) for d in (tree / "libs").iterdir() if d.is_dir())
for key, paths in cache.items():
    if key.startswith("INCLUDES_"):
        includes.extend(p for p in paths if p)
flags = cache["CXXFLAGS"] + ["-O0", "-Wno-deprecated-declarations", "-pthread"]
flags += ["-D" + d for d in cache["DEFINES"]] + ["-I" + str(tree / p) for p in dict.fromkeys(includes)]
link = ["-L" + str(lib), "-Wl,-rpath-link," + str(lib), "-lardour", "-lpbd", "-levoral", "-ltemporal", "-lmidipp"]
link += subprocess.check_output(["pkg-config", "--libs", "glibmm-2.4", "giomm-2.4", "libxml-2.0"], text=True).split()


def build_host(tmp, exe):
    options = flags.copy()
    if args.package:
        # Session layout changed between 37 and 43. Compile the matching helper
        # and override changed public headers, never link a newer common.cc.o.
        versions = set(re.findall(rb"\b9\.8-\d+-g([0-9a-f]{7,40})\x00", reference[0].read_bytes()))
        if len(versions) != 1:
            raise SystemExit("Cannot identify a unique 9.8 release revision")
        revision = versions.pop().decode("ascii")
        git = ["git", "-C", tree]
        print(f"Package {prefix}, revision {revision}", flush=True)

        def copy_source(name, target):
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(subprocess.check_output([*git, "show", f"{revision}:{name}"]))

        helper = tmp / "common.cc"
        copy_source("session_utils/common.cc", helper)
        copy_source("session_utils/common.h", tmp / "common.h")
        for header in ("session.h", "route.h"):
            copy_source(f"libs/ardour/ardour/{header}", tmp / "ardour" / header)
        if b'"ardour/lab_locale.h"' in helper.read_bytes():
            copy_source("libs/ardour/ardour/lab_locale.h", tmp / "ardour/lab_locale.h")
        options[:0] = ["-I" + str(tmp), '-DLOCALEDIR="' + str(prefix / "share/locale") + '"']
    else:
        helper = objects[0]
    subprocess.run([*cache["CXX"], *options, here / "test_latency_routes.cc", helper, *link, "-o", exe],
                   cwd=tmp, check=True)


def build_probe(tmp):
    exe = tmp / "routing"
    dll = tmp / "dll"
    (dll / "backends").mkdir(parents=True)
    (dll / "backends/libdummy_audiobackend.so").symlink_to(lib / "backends/libdummy_audiobackend.so")
    (dll / "panners").symlink_to(lib / "panners")
    env = {"PATH": "/usr/bin:/bin", "LC_ALL": "C", "TZ": "UTC", "LD_LIBRARY_PATH": str(lib),
           "ARDOUR_DLL_PATH": str(dll),
           "ARDOUR_CONFIG_PATH": str(prefix / "etc/ardour9"), "ARDOUR_DATA_PATH": str(prefix / "share/ardour9"),
           "ARDOUR_NO_PATCHFILES": "1"}
    for key in ("LV2_PATH", "LADSPA_PATH", "LXVST_PATH", "VST_PATH", "VST3_PATH"):
        (tmp / key).mkdir(mode=0o700)
        env[key] = str(tmp / key)
    bundle = tmp / "LV2_PATH/delay.lv2"
    bundle.mkdir()
    (bundle / "manifest.ttl").write_text("""@prefix lv2: <http://lv2plug.in/ns/lv2core#> .
@prefix doap: <http://usefulinc.com/ns/doap#> .
<urn:dawlab:latency-inverter> a lv2:Plugin ;
    doap:name "Latency Inverter" ;
    lv2:binary <delay.so> ;
    lv2:port
        [ a lv2:InputPort, lv2:AudioPort ; lv2:index 0 ; lv2:symbol "in" ; lv2:name "Input" ],
        [ a lv2:OutputPort, lv2:AudioPort ; lv2:index 1 ; lv2:symbol "out" ; lv2:name "Output" ],
        [ a lv2:OutputPort, lv2:ControlPort ; lv2:index 2 ; lv2:symbol "latency" ; lv2:name "Latency" ;
          lv2:designation lv2:latency ; lv2:portProperty lv2:reportsLatency, lv2:integer ;
          lv2:minimum 0 ; lv2:maximum 37 ],
        [ a lv2:InputPort, lv2:ControlPort ; lv2:index 3 ; lv2:symbol "enabled" ; lv2:name "Enabled" ;
          lv2:designation lv2:enabled ; lv2:portProperty lv2:toggled ;
          lv2:minimum 0 ; lv2:maximum 1 ; lv2:default 1 ] .
""")
    subprocess.run(cache["CC"] + ["-shared", "-fPIC", here / "test_latency_routes_delay.c",
                                 "-o", bundle / "delay.so"], cwd=tmp, check=True)
    build_host(tmp, exe)
    (tmp / "preset").mkdir()
    env["ARDOUR_EXPORT_FORMATS_PATH"] = str(tmp / "preset")
    (tmp / "preset/latency.preset").write_text("""<ExportPreset id="437f117a-5f30-4a43-992e-564d9858d709" name="Latency">
<ExportFormat id="20b4ab09-6452-4cb3-bd66-b921cdbd2942"/>
<ExportFilename><Folder relative="1" path="export"/>
<Field name="label" enabled="0"/><Field name="session" enabled="0"/>
<Field name="snapshot" enabled="0"/><Field name="timespan" enabled="1"/>
<Field name="revision" enabled="0"/><Field name="time" enabled="0"/><Field name="date" enabled="0"/>
</ExportFilename></ExportPreset>""")
    return exe, env


# Preserve the original fixed-delay assertions and aggregate them separately
# from PCM errors. A bad delay setting must not skip the WAV or later cases.
FIXED = {
    "On": (37,), "Bypass": (37,), "Off": (0,), "UnpluggedOff": (0,), "Isolated": (0,),
    "Reconnected": (37,), "ChainOn": (74, 37), "ChainOff": (37, 0),
}


def settled(reading):
    voice, published, dry, master, *chain = map(int, reading.split("/"))
    if not voice == published == master + dry:
        return False
    if chain:
        wet, wet_port, delay = chain
        return wet == voice == wet_port + 37 and wet_port == master + delay
    return True


def check_snapshot(path):
    # A connection may be persisted on either end. Check the union of both
    # directions in the file independently of the live port checks on reload.
    expected = {("Voice", "Dry", 1), ("Dry", "Master", 1)}
    if path.stem != "Isolated":
        expected.add(("Voice", "Wet", 1))
    if path.stem.startswith("Chain"):
        expected.update({("Wet", "Return", 1), ("Wet", "Tail", 1),
                         ("Return", "Master", 1), ("Return", "Master", 2)})
        if path.stem == "ChainOn":
            expected.add(("Tail", "Master", 1))
    elif path.stem in ("On", "Bypass", "Off", "Reconnected"):
        expected.update({("Wet", "Master", 1), ("Wet", "Master", 2)})
    edges = {tuple(sorted((f"{a}/audio_out 1", f"{b}/audio_in {n}"))) for a, b, n in expected}
    saved = set()
    for port in ET.parse(path).findall("./Routes/Route/IO/Port"):
        if port.get("type") == "audio":
            for peer in port.findall("Connection"):
                saved.add(tuple(sorted((port.attrib["name"], peer.attrib["other"]))))
    if saved != edges:
        raise RuntimeError(f"{path.name} missing {edges - saved}, unexpected {saved - edges}")


def run(exe, base_env, directory, mode, period, scenario):
    env = base_env.copy()
    work = directory / f"{scenario}-{mode}-{period}"
    work.mkdir()
    for key in ("HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_DATA_HOME",
                "XDG_STATE_HOME", "XDG_RUNTIME_DIR", "TMPDIR"):
        (work / key).mkdir(mode=0o700)
        env[key] = str(work / key)
    snapshot = RECONNECT[mode][0] if mode in RECONNECT else mode
    action = "reconnect" if mode in RECONNECT else "load"
    if mode == "seed":
        if extended:
            action = "immediate" if args.immediate_save else "extended"
        (work / "in.f32").write_bytes(struct.pack(f"<{FRAMES}f", *samples))
    else:
        source = directory / "cli-seed-256/Demo"
        if not (source / f"{snapshot}.ardour").is_file():
            raise RuntimeError(f"Missing saved snapshot {mode}")
        shutil.copytree(source, work / "Demo")
    proc = subprocess.run([exe, snapshot, str(period), str(FRAMES), scenario, str(args.step), action],
                          cwd=work, env=env, text=True, timeout=45,
                          stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    if proc.returncode or "[ERROR]" in proc.stdout or "[FATAL]" in proc.stdout:
        raise RuntimeError(f"{period} {mode} exited with {proc.returncode}\n{proc.stdout}")
    lines = proc.stdout.splitlines()
    if sum(line.startswith("PROBE ") for line in lines) != int(mode != "seed"):
        raise RuntimeError(f"Unexpected probe output for {period} {mode}\n{proc.stdout}")
    for line in lines:
        if line.startswith("PROBE "):
            fields = dict(pair.split("=", 1) for pair in line.split()[1:])
            route = RECONNECT[mode][1] if mode in RECONNECT else mode
            render = tuple(map(int, fields["render"].split("/")))
            delays = (render[2], *render[6:])
            if route in FIXED and delays != FIXED[route]:
                wrong_delay.append((scenario, period, mode, delays, FIXED[route]))
            if args.check_convergence:
                # Treat each observed point independently. A later refresh must
                # not hide an inconsistent first update, even if PCM cancels.
                for phase in ("patched", "changed", "render"):
                    if phase in fields and not settled(fields[phase]):
                        unstable.append((scenario, period, mode, phase))
            print(f"{period:4} {mode:15} {line[6:]}", end=" ", flush=True)
        elif line not in notices:
            notices.add(line)
            print(line, flush=True)
    if mode == "seed":
        for requested in args.modes:
            saved = RECONNECT[requested][0] if requested in RECONNECT else requested
            check_snapshot(work / "Demo" / f"{saved}.ardour")
    return work


def compare(wav, mode):
    data = payload(wav, "float")
    want = expected[GAINS[mode]]
    digest = hashlib.sha256(data).hexdigest()[:16]
    if data == want:
        print(f"PCM {digest} OK", flush=True)
        return True
    print(f"PCM {digest} FAIL", flush=True)
    # A shift is a diagnostic only. Never slide or crop for acceptance.
    got = struct.unpack(f"<{2 * FRAMES}I", data)
    ref = struct.unpack(f"<{2 * FRAMES}I", want)
    for channel, label in enumerate("LR"):
        actual, target = got[channel::2], ref[channel::2]
        bad = [i for i in range(FRAMES) if target[i] != actual[i]]
        if not bad:
            continue
        i = bad[0]
        print(f"  {label} mismatches={len(bad)} first={i} actual=0x{actual[i]:08x} expected=0x{target[i]:08x}")
        # The marker is the only pulse in this window. Verify the entire
        # shifted file including zero padding before reporting a pure shift.
        peaks = [j for j in range(65536 - 4096, 65536 + 4097) if actual[j]]
        if len(peaks) == 1 and target[65536]:
            shift = peaks[0] - 65536
            if all(x == (target[j - shift] if 0 <= j - shift < FRAMES else 0)
                   for j, x in enumerate(actual)):
                print(f"  {label} exact shift={shift:+d} frames (negative means early)")
    return False


# All nonzero amplitudes and sums have exact binary32 representations.
samples = [0.] * FRAMES
for i, pos in enumerate((0, 7, 37, 127, 4095, 8192, 16381, 33001, 65536, 91000, FRAMES - 1)):
    samples[pos] = (-1)**i * (i + 1) / 64
for i in range(33330, 33607):
    samples[i] = ((i * 13) % 109 - 54) / 256
expected = {}
for pair in set(GAINS.values()):
    values = [s * g if s and g else 0. for s in samples for g in pair]
    expected[pair] = struct.pack(f"<{2 * FRAMES}f", *values)

notices = set()
failures = []
wrong_delay = []
unstable = []
before = fingerprint()
for name, sha in before.items():
    print(name, sha, flush=True)
print(f"{FRAMES} stereo frames, 48 kHz float32")
print("loaded/[baseline/changed]/render = Voice playback / Voice output private / Dry delay / Master output private")
if any(m.startswith("Chain") for m in args.modes):
    print("Chain also reports Wet playback / Wet output private / Return delay")
with tempfile.TemporaryDirectory(prefix="lab-latency-") as directory:
    tmp = Path(directory)
    executable, environment = build_probe(tmp)
    run(executable, environment, tmp, "seed", 256, "cli")
    for scenario in args.scenario:
        print(f"Scenario {scenario}, Dummy latency increment={args.step}", flush=True)
        for block in args.blocks:
            for mode in args.modes:
                work = run(executable, environment, tmp, mode, block, scenario)
                if not compare(work / "out/Result.wav", mode):
                    failures.append((scenario, block, mode))
if fingerprint() != before:
    raise SystemExit("Native reference changed while testing. Discard these results.")
if wrong_delay:
    print(f"Incorrect compensation (actual, expected) in {wrong_delay}")
if unstable:
    print(f"Unsettled route delays in {unstable}")
if failures:
    raise SystemExit(f"PCM mismatches in {failures}")
if wrong_delay or unstable:
    raise SystemExit("PDC check failed")
print(f"PASS {len(args.blocks) * len(args.modes) * len(args.scenario)} exports")
