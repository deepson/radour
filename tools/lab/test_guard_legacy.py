#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Native Linux VST2 legacy restore with the integrated libardour, Dummy and bwrap."""
import argparse
import ast
import base64
import os
from pathlib import Path
import re
import shlex
import subprocess
import tempfile
import uuid
from xml.etree import ElementTree as ET

HERE = Path(__file__).resolve().parent
UID = str(int.from_bytes(b"LGp1", "big"))
NAME = "Lab Gain Probe"
LIBS = ("ardour/libardour", "evoral/libevoral", "temporal/libtemporal", "pbd/libpbd",
        "midi++2/libmidipp", "audiographer/libaudiographer", "ptformat/libptformat", "tk/suil/libsuil")


def build_driver(root, tmp):
    build = root / "build"
    cache = {}
    for line in (build / "c4che/_cache.py").read_text().splitlines():
        key, _, value = line.partition(" = ")
        if key in {"CXX", "CXXFLAGS", "DEFINES", "LXVST_SUPPORT", "WINDOWS_VST_SUPPORT"} or key.startswith("INCLUDES_"):
            cache[key] = ast.literal_eval(value)
    if not cache["LXVST_SUPPORT"] or cache.get("WINDOWS_VST_SUPPORT"):
        raise RuntimeError("Requires a Linux LXVST-only VST2 build")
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
    args += [HERE / "test_guard_legacy.cc", "libs/ardour/test/test_ui.cc"]
    args += [libs / (name + ".so") for name in LIBS]
    args += shlex.split(subprocess.check_output(
        ["pkg-config", "--libs", "giomm-2.4", "libxml-2.0"], text=True, env=env))
    subprocess.run(args + ["-o", tmp / "driver"], cwd=root, env=env, check=True)
    (tmp / "vst").mkdir()
    fixture = tmp / "vst/gain.so"
    subprocess.run(["cc", "-std=c11", "-O1", "-fPIC", "-shared", "-Wl,-z,defs",
                    "-Ilibs/ardour", "-Itools/lab/wine_probe", HERE / "test_guard_legacy.c",
                    "-o", fixture], cwd=root, env=env, check=True)
    os.utime(fixture, (1, 1))  # VST2 cache requires strictly newer mtime, even on a fast run.


def sandbox(root, tmp):
    libs = root / "build/libs"
    cmd = ["bwrap", "--unshare-net", "--unshare-pid", "--die-with-parent", "--new-session",
           "--clearenv", "--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp", "--tmpfs", "/run"]
    for folder in ("/usr", "/lib", "/lib64", "/bin", "/etc"):
        if Path(folder).exists():
            cmd += ["--ro-bind", folder, folder]
    # LADSPA_PATH augments the built-in system paths. Do not scan system plugins.
    for prefix in ("/usr", "/usr/local"):
        for sub in ("lib", "lib64"):
            for kind in ("ladspa", "lv2", "vst", "vst3"):
                folder = Path(prefix) / sub / kind
                if folder.is_dir():
                    cmd += ["--tmpfs", folder]
    for name in (*LIBS, "ctrl-interface/control_protocol/libardourcp"):
        lib = libs / (name + ".so")
        info = subprocess.check_output(["readelf", "-d", lib], text=True, env=dict(PATH=os.environ["PATH"], LC_ALL="C"))
        soname = re.search(r"SONAME.*?\[([^\]]+)\]", info)
        cmd += ["--ro-bind", lib, "/engine/" + (soname[1] if soname else lib.name)]
    dummy = libs / "backends/dummy/libdummy_audiobackend.so"
    cmd += ["--ro-bind", dummy, "/engine/backends/" + dummy.name]
    for panner in (libs / "panners").glob("*/*.so"):
        cmd += ["--ro-bind", panner, "/engine/panners/" + panner.name]
    cmd += ["--bind", tmp, "/test", "--chdir", "/test"]
    env = {"HOME": "home", "XDG_CONFIG_HOME": "config", "XDG_CACHE_HOME": "cache",
           "XDG_DATA_HOME": "data", "XDG_STATE_HOME": "state", "XDG_RUNTIME_DIR": "runtime"}
    for key, name in env.items():
        (tmp / name).mkdir(mode=0o700)
        cmd += ["--setenv", key, "/test/" + name]
    (tmp / "empty").mkdir()
    for key in ("LV2_PATH", "LADSPA_PATH", "VST_PATH", "VST3_PATH", "DAWLAB_YABRIDGE_LIBDIR",
                "ARDOUR_CONFIG_PATH", "ARDOUR_DATA_PATH"):
        cmd += ["--setenv", key, "/test/empty"]
    return cmd + ["--setenv", "LC_ALL", "C.UTF-8", "--setenv", "PATH", "/usr/bin:/bin",
                  "--setenv", "ARDOUR_DLL_PATH", "/engine", "--setenv", "LD_LIBRARY_PATH", "/engine",
                  "--setenv", "ARDOUR_BACKEND_PATH", "/engine/backends",
                  "--setenv", "ARDOUR_PANNER_PATH", "/engine/panners",
                  "--setenv", "LXVST_PATH", "/test/vst", "/test/driver"]


def nodes(tree):
    result = []
    for path in ("Routes/Route[@name='Dub']/Processor[@unique-id]",
                 "Playlists/Playlist/Region[@name='VoiceFX']/RegionFXPlugin",
                 "IOPlugins/IOPlug"):
        items = tree.findall(path)
        if len(items) != 1:
            raise AssertionError(f"Expected exactly one {path}, got {len(items)}")
        result.append(items[0])
    return result


def snapshot(path, expected_type, key):
    tree = ET.parse(path)
    values = {}
    for plugin, value in zip(nodes(tree), (0.25, 0.5, 0.75)):
        assert plugin.get("type") == expected_type and plugin.get("unique-id") == key
        param = plugin.find(f"{expected_type}/parameters")
        assert param is not None and float(param.get("param-0")) == value
        values[plugin.tag] = (plugin.attrib["id"], ET.canonicalize(ET.tostring(plugin), strip_text=True))
    return values


def check_presets(phase, log, uris):
    pre, user, rest = log.partition("LEGACY_USER_BEGIN")
    users, begin, rest = rest.partition("LEGACY_FACTORY_PRESETS_BEGIN")
    factory, end, after = rest.partition("LEGACY_FACTORY_PRESETS_END")
    if not (user and begin and end) or "LEGACY_PROBE_" in pre + users:
        raise AssertionError("Cache-only discovery or user-only lookup opened the SO\n" + log)
    reason = f"DAW Lab [BridgeUnavailable] LXVST {UID}"
    blocked = int(phase == "presets-blocked")
    if [part.count(reason) for part in (pre, users, factory, after)] != [blocked, 0, blocked, 0]:
        raise AssertionError("Wrong direct / user-only / factory guard decisions\n" + log)
    for part in (users, after):
        if re.findall(r"LEGACY_USER_URI (\S+)", part) != uris:
            raise AssertionError("Wrong user preset URIs or order\n" + log)
    opened = ["DSO", "FACTORY", "ID"]
    expected = {
        "presets-allowed": opened + ["OPEN", "PROGRAM_0", "PROGRAM_1", "PROGRAM_2", "CLOSE", "UNLOAD"],
        "presets-refuse-factory": opened + ["REFUSED", "UNLOAD"],
        "presets-bad-magic": opened + ["BAD_MAGIC", "UNLOAD"],
        "presets-no-dispatch": opened + ["NO_DISPATCH", "UNLOAD"],
        "presets-missing": [],
        "presets-blocked": [],
    }
    if re.findall(r"LEGACY_PROBE_(\w+)", factory) != expected[phase]:
        raise AssertionError(f"Wrong lifecycle for {phase}\n{log}")
    recall = opened + ["OPEN", "CLOSE", "UNLOAD"] if phase == "presets-allowed" else []
    if re.findall(r"LEGACY_PROBE_(\w+)", after) != recall:
        raise AssertionError("Wrong lifecycle after enumeration\n" + log)


def run_cases(tmp, cmd):
    session = tmp / "Voice"
    ini = tmp / "config/dawlab9/plugin-hosts.ini"

    def run(phase, source, target):
        result = subprocess.run(cmd + [phase, source, target], stdout=subprocess.PIPE,
                                stderr=subprocess.STDOUT, timeout=30, encoding="utf-8", errors="replace")
        log = result.stdout
        (tmp / (target + ".log")).write_text(log)
        if phase == "presets-blocked" and "LEGACY_PROBE_" in log:
            raise AssertionError("Factory preset enumeration opened a blocked LXVST\n" + log)
        if (result.returncode or f"LEGACY_OK {phase} {UID}" not in log or "CRITICAL" in log
                or "has no trash collector" in log):
            raise RuntimeError(f"{phase} {source} rc={result.returncode}\n{log}")
        loads, entries = log.count("LEGACY_PROBE_DSO"), log.count("LEGACY_PROBE_FACTORY")
        denials = log.count(f"DAW Lab [BridgeUnavailable] LXVST {UID}")
        if phase == "scan-blocked":
            assert not loads and not entries, log
            return
        if phase == "rescan":
            assert loads and entries, log
            return
        if phase.startswith("presets-"):
            check_presets(phase, log, uris)
            return
        if phase == "blocked":
            if loads or entries or denials != 3 or "that is unknown" in log:
                raise AssertionError(f"Expected three policy refusals without loading the DSO\n{log}")
        elif not loads or entries < 3 or denials:
            raise AssertionError("Positive control did not load the native module for all instances\n" + log)

    run("seed", "Voice", "Native")
    preset_file = ini.parent / "presets" / f"vst-{UID}"
    saved_presets = preset_file.read_bytes()
    presets = ET.fromstring(saved_presets)
    assert presets.tag == "VSTPresets" and len(presets) == 2
    uris = []
    for node, label, value in zip(presets, ("Голос & «Lead»", "Дубль <2>"), (0.25, 0.75)):
        assert node.tag == "Preset" and node.get("label") == label
        assert re.fullmatch(rf"VST:{UID}:x[0-9a-f]{{40}}", node.attrib["uri"])
        assert len(node) == 1 and node[0].tag == "Parameter" and node[0].get("index") == "0"
        assert float(node[0].get("value")) == value
        uris.append(node.attrib["uri"])
    assert uris[0] != uris[1]
    original = session / "Native.ardour"
    canonical = snapshot(original, "lxvst", UID)
    print("PASS  real Linux VST2 scan, route / region / IO gain = 0.25 / 0.5 / 0.75", flush=True)
    encoded = base64.b64encode(UID.encode()).decode()
    policy = (f"[Policy]\nversion=1\ngeneration={uuid.uuid4()}\n\n[Defaults]\nhost=Auto\n"
              f"wine=\nprefix=\ndxvk=false\nvkd3d=false\n\n[Plugin LXVST {encoded}]\nhost=Bridge\n")
    ini.parent.mkdir(parents=True, exist_ok=True)
    # mac-vst is only a serialized source tag. The sole descriptor and
    # executable in this private plugin path are the native Linux gain.
    for label, kind, key in (("Direct", "lxvst", UID), ("Cross", "mac-vst", UID),
                             ("ByName", "mac-vst", NAME)):
        tree = ET.parse(original)
        for node in nodes(tree):
            node.set("type", kind)
            node.set("unique-id", key)
            state = node.find("lxvst")
            state.tag = kind
            # A missing instance must preserve even unknown plugin-private data.
            ET.SubElement(state, "LegacyData", purpose="озвучка").text = "opaque-" + node.tag
        start = session / f"{label}.ardour"
        tree.write(start, encoding="utf-8", xml_declaration=True)
        expected = snapshot(start, kind, key)
        ini.write_text(policy, encoding="utf-8")
        source = label
        for suffix in ("Blocked", "Again"):
            target = label + suffix
            run("blocked", source, target)
            saved = snapshot(session / f"{target}.ardour", kind, key)
            for tag in expected:
                if saved[tag] != expected[tag]:
                    raise AssertionError(f"{target} changed {tag} XML\n{expected[tag]}\n{saved[tag]}")
            source = target
        ini.unlink()
        target = label + "Recovered"
        run("recover", source, target)
        restored = snapshot(session / f"{target}.ardour", "lxvst", UID)
        assert all(restored[tag][0] == canonical[tag][0] for tag in canonical)
        print(f"PASS  {kind} / {key}: two blocked opens, no DSO, exact missing XML, three live gains restored",
              flush=True)
    assert preset_file.read_bytes() == saved_presets
    for case in ("blocked", "missing", "refuse-factory", "bad-magic", "no-dispatch", "allowed"):
        if case == "blocked":
            ini.write_text(policy, encoding="utf-8")
        fail = tmp / case if case in ("refuse-factory", "bad-magic", "no-dispatch") else None
        if fail:
            fail.touch(exist_ok=False)
        run("presets-" + case, "Voice", "Presets-" + case)
        assert preset_file.read_bytes() == saved_presets
        if case == "missing":
            # The round-trip rename changes ctime. The newer module stamp
            # deliberately invalidates the descriptor used before this case.
            # Exercise cold discovery with only a per-ID bridge override, then
            # explicitly rescan the restored module before more cache-only tests.
            ini.write_text(policy, encoding="utf-8")
            run("scan-blocked", "Voice", "ScanBlocked")
            ini.unlink()
            run("rescan", "Voice", "Rescan")
            assert preset_file.read_bytes() == saved_presets
            print("PASS  stale cache after rename, cold scan refused under per-ID Bridge, explicit rescan", flush=True)
        if fail:
            fail.unlink()
        if case == "blocked":
            # Keep valid rows before and after each incomplete record. A
            # premature return must not silently truncate the list.
            presets.insert(1, ET.Element("Preset", uri="orphan"))
            presets.insert(2, ET.Element("Preset", label="Нет URI"))
            incomplete = ET.tostring(presets, encoding="utf-8", xml_declaration=True)
            preset_file.write_bytes(incomplete)
            run("presets-blocked", "Voice", "Presets-incomplete")
            assert preset_file.read_bytes() == incomplete
            preset_file.write_bytes(saved_presets)
            ini.unlink()
            print("PASS  incomplete records skipped without truncation or XML repair", flush=True)
        print(f"PASS  presets {case}, exact user records and unchanged XML", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", type=Path, default=HERE.parents[1],
                        help="Read-only integrated source tree with build, guard and tools/lab/wine_probe/gain.c")
    parser.add_argument("--presets", action="store_true", help="Compatibility flag. Preset checks always run.")
    options = parser.parse_args()
    if not __debug__:
        raise RuntimeError("Run without -O so XML assertions are enabled")
    root = options.source.resolve()
    with tempfile.TemporaryDirectory(prefix="legacy-guard-") as directory:
        tmp = Path(directory)
        build_driver(root, tmp)
        run_cases(tmp, sandbox(root, tmp))


if __name__ == "__main__":
    main()
