#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Exercise the actual packaged Ardour engine, not a standalone LV2 host."""
import argparse
from pathlib import Path
import resource
import subprocess
import sys
import tempfile
from typing import NamedTuple
import xml.etree.ElementTree as ET


class Probe(NamedTuple):
    name: str
    uri: str
    channels: int
    ordinal: int  # Ardour control number, excluding audio ports
    port: int     # LV2 port index
    first: float
    second: float
    symbol: str
    binary: str


PROBES = (
    Probe("LSP", "http://lsp-plug.in/plugins/lv2/comp_delay_mono",
          1, 12, 14, 0.375, 0.75, "g_out", "lsp-plugins.lv2/lsp-plugins-lv2.so"),
    Probe("Calf", "http://calf.sourceforge.net/plugins/StereoTools",
          2, 2, 6, 0.625, 0.875, "level_out", "calf.lv2/calf.so"),
    Probe("EQ10Q", "http://eq10q.sourceforge.net/eq/eq10qm",
          1, 2, 2, -6.25, 3.25, "output_gain", "sapistaEQv2.lv2/eq10qm.so"),
)


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def run(box, work, phase):
    root = "/opt/Студия " + phase
    lua = Path(__file__).resolve().with_suffix(".lua")
    args = ["bwrap", "--unshare-all", "--die-with-parent", "--new-session", "--clearenv",
            "--ro-bind", "/usr/lib", "/usr/lib", "--symlink", "usr/lib", "/lib",
            "--ro-bind", "/lib64/ld-linux-x86-64.so.2", "/lib64/ld-linux-x86-64.so.2",
            "--symlink", "usr/bin", "/bin",
            "--ro-bind", "/usr/bin/bash", "/usr/bin/bash",
            "--ro-bind", "/usr/bin/readlink", "/usr/bin/readlink"]
    for base in ("/usr/lib", "/usr/lib/x86_64-linux-gnu"):
        for folder in ("lv2", "calf", "lsp-plugins", "ardour9", "ladspa", "lxvst", "vst", "vst3", "clap"):
            path = base + "/" + folder
            if Path(path).is_dir():
                args += ["--tmpfs", path]
    args += ["--dev", "/dev", "--proc", "/proc", "--tmpfs", "/tmp", "--dir", "/empty",
             "--dir", "/tmp/home", "--perms", "0700", "--dir", "/tmp/runtime",
             "--ro-bind", str(box), root, "--ro-bind", str(lua), "/test.lua",
             "--bind", str(work), "/work", "--chdir", "/work"]
    if phase == "masked":
        args += ["--tmpfs", root + "/lib/ardour9/LV2/calf.lv2"]
    env = {"HOME": "/tmp/home", "TMPDIR": "/tmp", "XDG_RUNTIME_DIR": "/tmp/runtime",
           "PATH": "/usr/bin:/bin", "LC_ALL": "C.UTF-8", "TZ": "UTC", "OMP_NUM_THREADS": "1"}
    for kind in ("CACHE", "CONFIG", "STATE", "DATA"):
        env["XDG_" + kind + "_HOME"] = "/tmp/" + kind.lower()
    for kind in ("LV2", "LADSPA", "LXVST", "VST", "VST3", "VAMP", "CLAP"):
        env[kind + "_PATH"] = "/empty"
    for key, value in env.items():
        args += ["--setenv", key, value]
    # Stop getopt before the negative EQ gain. Never run outside bubblewrap.
    args += ["--", root + "/bin/ardour9-lua", "--", "/test.lua", phase]
    for probe in PROBES:
        args += list(map(str, probe[:7]))
    result = subprocess.run(args, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                            stderr=subprocess.STDOUT, encoding="utf-8", errors="replace",
                            env={"PATH": "/usr/bin:/bin"}, timeout=90)
    lines = result.stdout.splitlines()
    diagnostics = "\n".join(line for line in lines if not line.startswith("MAP|"))
    require(result.returncode == 0 and lines.count("COMPLETE|" + phase) == 1,
            f"{phase}: bwrap/luasession exit {result.returncode}\n{diagnostics[-3000:]}")
    if phase != "masked":
        for line in lines:
            if line.startswith(("[WARNING]", "[ERROR]", "error:", "lilv_world_")):
                print(line, file=sys.stderr)
    return root, lines


def check_maps(root, lines, masked):
    """Require the executable mappings in this process, including the host itself."""
    files = {Path(line[4:]) for line in lines if line.startswith("MAP|")}
    lib = Path(root) / "lib/ardour9"
    for path in (lib / "luasession", lib / "backends/libdummy_audiobackend.so"):
        require(path in files, f"not mapped: {path}")
    engines = [p for p in files if p.name == "libardour.so" or p.name.startswith("libardour.so.")]
    require(len(engines) == 1 and engines[0].parent == lib, f"wrong engine mappings: {engines}")
    for probe in PROBES:
        path = lib / "LV2" / probe.binary
        expected = set() if masked and probe.name == "Calf" else {path}
        actual = {p for p in files if p.name == path.name}
        require(actual == expected, f"{probe.name} mappings: {actual}, expected {expected}")


def only(nodes, what):
    require(len(nodes) == 1, f"expected one {what}, got {len(nodes)}")
    return nodes[0]


def verify_session(session, lines, phase):
    """Cross-check XML and external LV2 state against the live inserts, before cleanup."""
    work = session.parent.parent
    require(session.resolve(strict=True).is_relative_to(work), "external session")
    xml = ET.parse(session).getroot()
    require(xml.tag == "Session" and xml.get("sample-rate") == "48000", "wrong session")
    ids = {}
    for probe in PROBES:
        name = probe.name
        route = only(xml.findall(f"Routes/Route[@name='{name}']"), name)
        proc = only(route.findall("Processor[@unique-id]"), name + " processor")
        require(proc.get("type") == "lv2" and proc.get("unique-id") == probe.uri
                and proc.get("active") == "1" and proc.get("count") == "1", str(proc.attrib))
        ids[name] = (route.attrib["id"], proc.attrib["id"])
        lv2 = only(proc.findall("lv2"), name + " state")
        port = only(lv2.findall(f"Port[@symbol='{probe.symbol}']"), probe.symbol)
        control = only(proc.findall(f"Controllable[@symbol='{probe.symbol}']"), name + " control")
        expected = probe.first if phase == "create" else probe.second
        require(control.get("parameter") == str(probe.port)
                and float(port.attrib["value"]) == float(control.attrib["value"]) == expected,
                f"{name}: expected {probe.symbol}={expected}, got {port.attrib}, {control.attrib}")
        if name == "LSP":
            state = session.parent / "plugins" / proc.attrib["id"] / lv2.attrib["state-dir"]
            for filename in ("manifest.ttl", "state.ttl"):
                path = (state / filename).resolve(strict=True)
                require(path.is_relative_to(work), f"external state: {path}")
                ttl = path.read_text(encoding="utf-8")
                require(f"lv2:appliesTo <{probe.uri}>" in ttl, f"bad LSP {filename}")

        records = [line.split("|") for line in lines if line.startswith(f"INSTANCE|{name}|")]
        if phase == "masked" and name == "Calf":
            require(not records and lines.count("ABSENT|" + probe.uri) == 1, "Calf not masked")
            continue
        record = only(records, name + " live instance")
        require(len(record) == 7 and record[2:5] == [*ids[name], probe.uri]
                and float(record[6]) == expected, f"live/XML mismatch: {record}")
        print(f"  {probe.uri}  route/insert={'/'.join(ids[name])}  "
              f"{probe.symbol}={record[5]} -> {record[6]}")
    return ids


def exercise_studio(box):
    for path in ["bin/ardour9-lua", "lib/ardour9/luasession",
                 *(f"lib/ardour9/LV2/{p.binary}" for p in PROBES)]:
        file = box / path
        require(file.is_file() and file.resolve().is_relative_to(box),
                f"expected extended DAW Lab installation, missing or external: {file}")
    with tempfile.TemporaryDirectory(prefix="studio-lv2-", dir="/tmp") as directory:
        work = Path(directory)
        session = work / "Probe/Probe.ardour"
        original = saved = None
        for phase in ("create", "edit", "check", "masked"):
            print(f"{phase}: fresh profile, /opt/Студия {phase}", flush=True)
            root, lines = run(box, work, phase)
            check_maps(root, lines, phase == "masked")
            ids = verify_session(session, lines, phase)
            if phase == "create":
                original = ids
            else:
                require(ids == original, f"route/insert IDs changed: {ids} vs {original}")
            if phase == "edit":
                saved = session.read_bytes()
            elif phase in ("check", "masked"):
                require(session.read_bytes() == saved, f"{phase}: unexpected XML rewrite")
    print("PASS: Dummy 48000, 3 bundled LV2 inserts, 2 saves, 2 reloads, masked Calf absent")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("box", type=Path, help="root of the extended Linux installation")
    options = parser.parse_args()
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    try:
        exercise_studio(options.box.resolve(strict=True))
    except (OSError, RuntimeError, subprocess.TimeoutExpired, ET.ParseError, KeyError, ValueError) as e:
        sys.exit(f"FAIL: {e}")
