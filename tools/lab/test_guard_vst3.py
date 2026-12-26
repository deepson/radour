#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Isolated test of VST3/LV2 Bridge refusals in a prebuilt DAW Lab."""
import argparse
import ast
import platform
import base64
import hashlib
import os
from pathlib import Path
import shlex
import subprocess
import tempfile
import uuid
from xml.etree import ElementTree as ET

from test_guard_legacy import LIBS, sandbox

HERE = Path(__file__).resolve().parent
IDS = ("4441574C414247554152445653543331", "urn:dawlab:guard-lv2")
FORMATS = ("VST3", "LV2")


def fingerprint(root):
    lib = root / "build/libs/ardour/libardour.so"
    with lib.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def build_driver(root, tmp, driver="test_guard_vst3.cc"):
    if platform.machine() != "x86_64":
        raise RuntimeError("The synthetic bundle uses the x86_64-linux layout")
    build = root / "build"
    cache = {}
    for line in (build / "c4che/_cache.py").read_text().splitlines():
        key, _, value = line.partition(" = ")
        if key in {"CXX", "CXXFLAGS", "DEFINES", "LXVST_SUPPORT", "VST3_SUPPORT", "WINDOWS_VST_SUPPORT"} or key.startswith("INCLUDES_"):
            cache[key] = ast.literal_eval(value)
    if not cache["VST3_SUPPORT"] or not cache["LXVST_SUPPORT"] or cache.get("WINDOWS_VST_SUPPORT"):
        raise RuntimeError("Requires Linux with VST3, LXVST and no Windows VST")
    env = dict(PATH=os.environ["PATH"], LC_ALL="C", HOME=str(tmp), TMPDIR=str(tmp))
    libs = build / "libs"
    symbols = subprocess.check_output(["nm", "-DC", libs / "ardour/libardour.so"], text=True, env=env)
    if "DAWLab::PluginGuard::allow(" not in symbols:
        raise RuntimeError("The read-only libardour must already include PluginGuard")
    includes = ["libs/ardour/test", "libs", str(libs)]
    for base in (libs, root / "libs"):
        for folder in (base, base / "ctrl-interface"):
            includes.extend(str(p) for p in folder.iterdir() if p.is_dir())
    for key in cache:
        if key.startswith("INCLUDES_"):
            includes.extend(p for p in cache[key] if p)
    args = cache["CXX"] + cache["CXXFLAGS"] + ["-O0", "-Wno-deprecated-declarations", "-pthread"]
    args += ["-D" + d for d in cache["DEFINES"]] + ["-I" + p for p in dict.fromkeys(includes)]
    args += [HERE / driver, "libs/ardour/test/test_ui.cc"]
    args += [libs / (name + ".so") for name in LIBS]
    args += shlex.split(subprocess.check_output(
        ["pkg-config", "--libs", "giomm-2.4", "libxml-2.0"], text=True, env=env))
    subprocess.run(args + ["-o", tmp / "driver"], cwd=root, env=env, check=True)
    layout = tmp / "vst3/GuardV3.vst3/Contents/x86_64-linux"
    layout.mkdir(parents=True)
    lib = layout / "GuardV3.so"
    common = ["-O1", "-fPIC", "-shared", "-Wl,-z,defs", "-Wall", "-Wextra", "-Werror"]
    subprocess.run(["c++", "-std=c++17", *common, "-Ilibs/vst3", HERE / "test_guard_vst3_module.cc",
                    "-o", lib], cwd=root, env=env, check=True)
    os.utime(lib, (1, 1))  # Keep the scanner cache newer than its input.
    bundle = tmp / "lv2/Gain.lv2"
    dynamic = tmp / "dynamic/Manifest.lv2"
    for folder in (bundle, dynamic):
        folder.mkdir(parents=True)
    flags = shlex.split(subprocess.check_output(["pkg-config", "--cflags", "lv2"], env=env, text=True))
    for target, mode in ((bundle / "gain.so", "DSP"), (bundle / "ui.so", "UI"),
                         (dynamic / "manifest.so", "MANIFEST")):
        subprocess.run(["cc", "-std=c11", *common, *flags, "-DTEST_" + mode, HERE / "test_guard_vst3_lv2.c",
                        "-o", target], cwd=root, env=env, check=True)
    (bundle / "manifest.ttl").write_text(MANIFEST)
    (dynamic / "manifest.ttl").write_text(DYNAMIC)


DYNAMIC = """@prefix lv2: <http://lv2plug.in/ns/lv2core#> .
<urn:dawlab:test-manifest> a <http://lv2plug.in/ns/ext/dynmanifest#DynManifest> ;
    lv2:binary <manifest.so> .
"""

MANIFEST = """@prefix lv2: <http://lv2plug.in/ns/lv2core#> .
@prefix doap: <http://usefulinc.com/ns/doap#> .
@prefix pset: <http://lv2plug.in/ns/ext/presets#> .
@prefix ui: <http://lv2plug.in/ns/extensions/ui#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .

<urn:dawlab:guard-lv2> a lv2:Plugin ;
    lv2:binary <gain.so> ; doap:name "GuardLV2" ; ui:ui <urn:dawlab:guard-ui> ;
    lv2:port
      [ a lv2:InputPort, lv2:AudioPort ; lv2:index 0 ; lv2:symbol "inl" ; lv2:name "In L" ],
      [ a lv2:InputPort, lv2:AudioPort ; lv2:index 1 ; lv2:symbol "inr" ; lv2:name "In R" ],
      [ a lv2:OutputPort, lv2:AudioPort ; lv2:index 2 ; lv2:symbol "outl" ; lv2:name "Out L" ],
      [ a lv2:OutputPort, lv2:AudioPort ; lv2:index 3 ; lv2:symbol "outr" ; lv2:name "Out R" ],
      [ a lv2:InputPort, lv2:ControlPort ; lv2:index 4 ; lv2:symbol "gain" ; lv2:name "Gain" ;
        lv2:default 0.75 ; lv2:minimum 0.0 ; lv2:maximum 1.0 ] .
<urn:dawlab:guard-ui> a ui:GtkUI ; ui:binary <ui.so> .
<urn:dawlab:quiet> a pset:Preset ; lv2:appliesTo <urn:dawlab:guard-lv2> ;
    rdfs:label "Quiet" ; rdfs:comment "Synthetic factory preset" ;
    lv2:port [ lv2:symbol "gain" ; pset:value 0.125 ] .
"""


def isolated(root, tmp):
    cmd = sandbox(root, tmp)
    assert cmd[-1] == "/test/driver"
    # The VST2 harness already masks the four standard VST3 plugin directories.
    # Also hide system user-preset search paths and select only our LV2 bundle.
    for directory in ("/usr/share/vst3", "/usr/local/share/vst3"):
        if Path(directory).is_dir():
            cmd[-1:-1] = ["--tmpfs", directory]
    cmd[cmd.index("LV2_PATH") + 1] = "/test/lv2"
    return cmd


def write_policy(tmp, mask):
    path = tmp / "config/dawlab9/plugin-hosts.ini"
    path.parent.mkdir(parents=True, exist_ok=True)
    data = (f"[Policy]\nversion=1\ngeneration={uuid.uuid4()}\n\n[Defaults]\nhost=Bridge\n"
            "wine=\nprefix=\ndxvk=false\nvkd3d=false\n")
    for bit, (fmt, uid) in enumerate(zip(FORMATS, IDS)):
        mode = "Bridge" if mask & (1 << bit) else "InProcess"
        data += f"\n[Plugin {fmt} {base64.b64encode(uid.encode()).decode()}]\nhost={mode}\n"
    path.write_text(data)


def invoke(cmd, root, tmp, phase, mask, source="Voice", target="Seed"):
    write_policy(tmp, mask)
    events = tmp / "events"
    events.write_text("")
    args = list(cmd)
    if phase == "external":
        scanner = "fst/ardour-vst3-scanner"
        wrapper = "vfork/ardour-exec-wrapper"
        for item in (scanner, wrapper):
            args[-1:-1] = ["--ro-bind", root / "build/libs" / item, "/engine/" + item]
    if phase == "manifest":
        args[args.index("LV2_PATH") + 1] += ":/test/dynamic"
    p = subprocess.run(args + [phase, source, target, str(mask)], timeout=40, stdout=subprocess.PIPE,
                       stderr=subprocess.STDOUT, encoding="utf-8", errors="replace")
    log = p.stdout
    trace = [line.split() for line in events.read_text().splitlines()]
    if (p.returncode or f"GUARD_OK {phase}" not in log or "CRITICAL" in log
            or "failed to load chunk-data" in log or "has no trash collector" in log):
        raise RuntimeError(f"{phase} {source} rc={p.returncode}\n{log}\n{trace}")
    return log, trace


def check_execution(log, trace, mask, catalog=False):
    pid, first = trace[0]
    assert first == "driver.start" and trace[1] == [pid, "driver.catalog"], trace
    assert all(process == pid for process, _ in trace), trace
    events = [event for _, event in trace[2:]]
    assert "that is unknown" not in log and not any(e.startswith("ui.") for e in events), (log, trace)
    for bit, (fmt, uid) in enumerate(zip(FORMATS, IDS)):
        denied = bool(mask & (1 << bit))
        assert log.count(f"DAW Lab [BridgeUnavailable] {fmt} {uid}") == int(denied), log
        markers = [e for e in events if e.startswith(fmt.lower() + ".")]
        if denied:
            assert not markers, trace
        else:
            assert markers.count(fmt.lower() + ".create") == 1, trace
            assert fmt.lower() + ".dso" in markers, trace
            if bit == 0:
                assert "vst3.view" in markers and "vst3.entry" in markers, trace
    if catalog:
        assert not events, trace


def inserts(path):
    tree = ET.parse(path)
    items = tree.findall("Routes/Route[@name='Dub']/Processor[@unique-id]")
    assert tuple(p.get("unique-id") for p in items) == IDS
    assert items[0].find("vst3/Port[@id='42']").get("value") == "0.625"
    assert items[1].find("lv2/Port[@symbol='gain']").get("value") == "0.25"
    assert base64.b64decode(items[0].findtext("vst3/chunk")).startswith(b"VST3")
    return items


def external_scan(cmd, root, tmp):
    _, events = invoke(cmd, root, tmp, "external", 3)
    pid = events[0][0]
    assert events[0][1] == "driver.start" and events[-1] == [pid, "driver.catalog"], events
    children = {process for process, _ in events[1:-1]}
    assert len(children) == 1 and pid not in children, events
    assert [event for _, event in events[1:-1]] == ["vst3.dso", "vst3.entry", "vst3.create"], events
    print("PASS  full scan with Bridge: only scanner child ran VST3, no LV2 DSP/UI", flush=True)


def cases(root, tmp, strict):
    cmd = isolated(root, tmp)
    external_scan(cmd, root, tmp)
    session = tmp / "Voice"

    def run(phase, mask, source, target, active=True):
        log, trace = invoke(cmd, root, tmp, phase, mask, source, target)
        check_execution(log, trace, mask)
        saved = inserts(session / (target + ".ardour"))
        assert all(p.get("active") == str(int(active)) for p in saved)
        if phase != "seed":
            before = inserts(session / (source + ".ardour"))
            for bit, (old, new) in enumerate(zip(before, saved)):
                assert old.get("id") == new.get("id")
                if mask & (1 << bit):
                    def xml(node):
                        return ET.canonicalize(ET.tostring(node), strip_text=True)
                    assert xml(old) == xml(new), (source, target, xml(old), xml(new))
        return saved

    seed = run("seed", 0, "Voice", "Seed")
    print(ET.parse(session / "Seed.ardour").find("ProgramVersion").attrib["created-with"], flush=True)
    preset = tmp / "home/.vst3/presets/DAWLab/GuardV3"
    preset.mkdir(parents=True)
    (preset / "Voice.vstpreset").write_bytes(base64.b64decode(seed[0].findtext("vst3/chunk")))
    for mode in ("catalog", "manifest"):
        log, events = invoke(cmd, root, tmp, mode, 3)
        check_execution(log, events, 3, catalog=True)
    print("PASS  cached metadata, user VST3 and factory LV2 presets, dynamic manifest, both direct refusals",
          flush=True)
    for bit, fmt in enumerate(FORMATS):
        mask = 1 << bit
        run("keep", mask, "Seed", fmt + "Missing")
        run("keep", mask, fmt + "Missing", fmt + "Again")
        run("keep", 0, fmt + "Again", fmt + "Restored")
        print(f"PASS  {fmt}: two missing saves, live neighbour, editor query and explicit InProcess recovery",
              flush=True)
    run("disable", 0, "Seed", "Off", active=False)
    run("keep", 3, "Off", "OffMissing", active=False)
    run("enable", 0, "OffMissing", "Enabled")
    run("keep", 0, "Enabled", "Reopened")
    print("PASS  both bypassed, both missing, restored bypass, explicitly enabled and reopened", flush=True)

    # Move only this test's fresh cache aside. No scanner in the final sandbox.
    (tmp / "cache").rename(tmp / "external-cache")
    (tmp / "cache").mkdir(mode=0o700)
    _, events = invoke(cmd, root, tmp, "internal", 3)
    pid = events[0][0]
    assert all(process == pid for process, _ in events), events
    assert not any(e.startswith(("lv2.", "ui.")) for _, e in events), events
    if any(e.startswith("vst3.") for _, e in events):
        print(f"FINDING  no external scanner, Bridge, cold cache: {events}", flush=True)
        if strict:
            raise AssertionError("Internal discovery executed VST3 in the host under Bridge")
    else:
        print("PASS  no VST3 execution during scanner-less discovery")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", type=Path, default=HERE.parents[1], help="Read-only integrated tree with build")
    parser.add_argument("--strict-scan", action="store_true", help="Fail if cold internal discovery executes VST3")
    options = parser.parse_args()
    if not __debug__:
        raise RuntimeError("Run without -O so test assertions are enabled")
    root = options.source.resolve()
    with tempfile.TemporaryDirectory(prefix="guard-vst3-") as directory:
        tmp = Path(directory)
        before = fingerprint(root)
        print("libardour SHA-256", before, flush=True)
        build_driver(root, tmp)
        cases(root, tmp, options.strict_scan)
        assert before == fingerprint(root), "libardour changed during the test, rerun with a stable build"
