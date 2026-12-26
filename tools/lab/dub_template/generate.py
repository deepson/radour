#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Create and reopen a clean two-actor dubbing session with the packaged Ardour CLI."""
import argparse
import base64
import json
import os
from pathlib import Path
import resource
import stat
import subprocess
import sys
import tempfile
import uuid
import xml.etree.ElementTree as ET

HERE = Path(__file__).resolve().parent
MAX_BYTES, BLOCK = 32 * 1024 * 1024, 192 * 1024
ACTORS = ("Ника", "Ян")
MODES = ("region", "placeholder", "hidden")
RATE, FRAMES = 48000, 192000
PRESET = "873b5a40-a3a6-42bb-af9b-0b2ee505638c"


def sandbox(box, work, phase):
    root = "/opt/Студия " + phase
    lua = HERE / "template.lua"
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
             "--ro-bind", str(box), root]
    if work is not None:
        args += ["--ro-bind", str(lua), "/test.lua",
                 "--bind", str(work), "/work", "--chdir", "/work"]
    if (box / "runtime").is_dir():
        args += ["--tmpfs", root + "/runtime"]
    lv2 = "lib/ardour9/LV2"
    args += ["--tmpfs", f"{root}/{lv2}"]
    # No system or optional packages, even if an extended box is supplied.
    for bundle in ("a-comp", "a-eq", "a-reverb", "reasonablesynth"):
        rel = f"{lv2}/{bundle}.lv2"
        require((box / rel).resolve(strict=True).is_relative_to(box), f"external bundle: {rel}")
        args += ["--ro-bind", str(box / rel), f"{root}/{rel}"]
    args += ["--remount-ro", f"{root}/{lv2}"]
    env = {"HOME": "/tmp/home", "TMPDIR": "/tmp", "XDG_RUNTIME_DIR": "/tmp/runtime",
           "PATH": "/usr/bin:/bin", "LC_ALL": "C.UTF-8", "TZ": "UTC", "OMP_NUM_THREADS": "1",
           "ARDOUR_EXPORT_FORMATS_PATH": "/work/preset"}
    for kind in ("CACHE", "CONFIG", "STATE", "DATA"):
        env["XDG_" + kind + "_HOME"] = "/tmp/" + kind.lower()
    for kind in ("LV2", "LADSPA", "LXVST", "VST", "VST3", "VAMP", "CLAP"):
        env[kind + "_PATH"] = "/empty"
    for key, value in env.items():
        args += ["--setenv", key, value]
    return root, args


def run(box, work, phase):
    print(f"{phase}: isolated Dummy", flush=True)
    root, args = sandbox(box, work, phase)
    lv2 = "lib/ardour9/LV2"
    # Never run the launcher outside this mount namespace.
    args += ["--", root + "/bin/ardour9-lua", "--", "/test.lua", phase, str(FRAMES), PRESET]
    result = subprocess.run(args, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                            stderr=subprocess.STDOUT, encoding="utf-8", errors="replace",
                            env={"PATH": "/usr/bin:/bin"}, timeout=90)
    lines = result.stdout.splitlines()
    require(result.returncode == 0 and lines.count("COMPLETE|" + phase) == 1,
            f"{phase}: bwrap/luasession exit {result.returncode}\n{result.stdout[-3000:]}")
    mapped = {line[4:] for line in lines if line.startswith("MAP|")}
    for ace in ("a-comp", "a-eq", "a-reverb"):
        require(f"{root}/{lv2}/{ace}.lv2/{ace}.so" in mapped, f"{phase}: missing bundled {ace}")


def require(ok, message):
    if not ok:
        raise RuntimeError(message)


def verify_xml(data):
    """Check the persisted graph independently of the live Lua port checks."""
    xml = ET.fromstring(data)
    require(xml.get("sample-rate") == "48000" and not xml.findall("Sources/Source")
            and not xml.findall(".//Region"), "expected an empty 48 kHz session")
    routes = {r.attrib["name"]: r for r in xml.findall("Routes/Route")}
    require(len(xml.findall("Routes/Route")) == 6 and
            set(routes) == {"Ника", "Ян", "M&E", "Голоса", "Комната", "Master"}, "route list")
    for name, channels in (("Ника", 1), ("Ян", 1), ("M&E", 2)):
        track = routes[name]
        inputs = track.findall("IO[@direction='Input']/Port")
        armed = track.find("Controllable[@name='rec-enable']")
        require(armed is not None and armed.get("value") == "0" and len(inputs) == channels
                and all(p.find("Connection") is None for p in inputs), f"unsafe input: {name}")
    if xml.find(".//ExtConnection[@other]") is not None:
        for port in xml.findall(".//Port"):
            ext = port.find("ExtConnection[@other]")
            if ext is not None:
                raise RuntimeError(f"external connection: {port.get('name')} -> {ext.get('other')}")
        raise RuntimeError("external connection")
    require(not routes["Master"].findall("IO[@direction='Output']/Port/Connection"),
            "master should have no hardware destination")
    plugins = sorted(p.attrib["unique-id"] for p in xml.findall(".//Processor[@unique-id]"))
    require(plugins == ["urn:ardour:a-comp#stereo", "urn:ardour:a-eq", "urn:ardour:a-eq",
                        "urn:ardour:a-reverb"], f"unexpected plug-ins: {plugins}")

    voices = routes["Голоса"]
    procs = voices.findall("Processor")
    order = [p.get("type") for p in procs if p.get("type") in ("send", "amp", "intsend")]
    require(order == ["send", "amp", "intsend"], f"key/fader/room order: {order}")
    aux = voices.find("Processor[@type='intsend']")
    require(aux.get("target") == routes["Комната"].get("id") and aux.get("allow-feedback") == "0",
            "wrong return or feedback")
    # Match both directions and reject extra connections (especially direct actor → Master).
    expected = []
    for src, dst in (("Ника", "Голоса"), ("Ян", "Голоса"), ("M&E", "Master"),
                     ("Голоса", "Master"), ("Комната", "Master")):
        for ch in (1, 2):
            expected.append((f"{src}/audio_out {ch}", f"{dst}/audio_in {ch}"))
    key_ports = voices.findall("Processor[@type='send']/IO/Port")
    detector = routes["M&E"].findall("Processor/Processor[@type='sidechain']/IO/Port")
    require(len(key_ports) == 2 and len(detector) == 1, "wrong key channel count")
    expected.extend((p.attrib["name"], detector[0].attrib["name"]) for p in key_ports)
    actual = [(port.attrib["name"], c.attrib["other"])
              for port in xml.findall(".//IO/Port") for c in port.findall("Connection")]
    require(sorted(actual) == sorted(expected + [(b, a) for a, b in expected]), "unexpected wiring")


def destination(box, out):
    require(not out.is_symlink(), f"refusing symlink: {out}")
    target = out.resolve()
    require(not target.is_relative_to(box), "destination inside DAW Lab")
    require(not target.exists() or (target.is_dir() and not any(target.iterdir())),
            f"choose a new or empty directory: {out}")
    return target


def parse(box, raw, patterns):
    """Run only the packaged Rust parser and filters. No source path is mounted."""
    root, args = sandbox(box, None, "parse")
    lib = root + "/lib/ardour9"
    args += ["--ro-bind", "/usr/bin/python3", "/usr/bin/python3",
             "--ro-bind", str(HERE / "cue_reader.py"), "/reader.py",
             "--setenv", "LD_LIBRARY_PATH", lib, "--", "/usr/bin/python3", "-IB",
             "/reader.py", lib + "/libardour.so"]
    result = subprocess.run(args, input=json.dumps(patterns).encode() + b"\n" + raw,
                            capture_output=True, env={"PATH": "/usr/bin:/bin"}, timeout=90)
    if result.returncode:
        reason = result.stderr.decode(errors="replace").strip()[-2000:]
        raise RuntimeError(f"DAW Lab ({result.returncode}): {reason}")
    return json.loads(result.stdout)


def valid_role(name):
    # ASS may contain internal non-breaking spaces. Keep the actual character
    # for literal matching, without admitting control or format characters.
    return bool(name and name.strip() == name and
                all(ch.isprintable() or ch in "\u00a0\u202f" for ch in name))


def literal(name):
    require(valid_role(name), "invalid role name")
    return r"(?i)\A" + "".join(("\\" if ch in r"\.^$*+?{}[]()|" else "") + ch for ch in name) + r"\z"


def read_source(path):
    require(path.suffix.lower() in (".ass", ".srt"), "expected an explicit ASS or SRT file")
    require(not path.is_symlink() and path.is_file(), "expected a regular subtitle file")
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd, "rb") as stream:
        info = os.fstat(fd)
        require(stat.S_ISREG(info.st_mode) and 0 < info.st_size <= MAX_BYTES, "expected 1 byte to 32 MiB")
        raw = stream.read(info.st_size + 1)
        require(len(raw) == info.st_size and os.fstat(fd).st_mtime_ns == info.st_mtime_ns,
                "subtitles changed during import")
    return raw


def embed(data, source, raw, patterns, lead, modes):
    xml = ET.fromstring(data)
    extra = xml.find("Extra")
    if extra is None:
        extra = ET.SubElement(xml, "Extra")
    require(not xml.findall("Extra/DAWLabSubtitles"), "unexpected existing subtitles")
    defaults = {"lead-ms": str(lead), "offset-ms": "0", "match": "0",
                "pattern": "", "visible": "0", "lane": "0"}
    # Match the first document import in SubtitleCommand. No media or fake regions.
    stamp = str(uuid.uuid4())
    node = ET.SubElement(extra, "DAWLabSubtitles", defaults, version="1", source=source,
                         revision=stamp, **{"document-id": stamp})
    for start in range(0, len(raw), BLOCK):
        ET.SubElement(node, "Chunk").text = base64.b64encode(raw[start:start + BLOCK]).decode("ascii")
    # The editor paints either directly on the audio track or in a child cue lane.
    for actor, pattern, mode in zip(ACTORS, patterns, modes):
        route = xml.find(f"Routes/Route[@name='{actor}']")
        settings = dict(defaults, pattern=pattern, visible=str(int(mode != "hidden")),
                        lane=str(int(mode == "placeholder")))
        ET.SubElement(node, "Track", settings, id=route.attrib["id"])
    return ET.tostring(xml, encoding="utf-8", xml_declaration=True)


def inspect_subtitles(box, data):
    xml = ET.fromstring(data)
    nodes = xml.findall("Extra/DAWLabSubtitles")
    require(len(nodes) == 1, "expected one embedded subtitle document")
    node = nodes[0]
    require(node.get("version") == "1" and node.get("source"), "invalid subtitle header")
    chunks = node.findall("Chunk")
    require(0 < len(chunks) <= (MAX_BYTES + BLOCK - 1) // BLOCK and
            all(0 < len(c.text or "") <= BLOCK * 4 // 3 for c in chunks), "invalid subtitle chunks")
    raw = b"".join(base64.b64decode(c.text, validate=True) for c in chunks)
    require(len(raw) <= MAX_BYTES, "embedded subtitles too large")
    ids = [xml.find(f"Routes/Route[@name='{a}']").attrib["id"] for a in ACTORS]
    tracks = node.findall("Track")
    require(len(tracks) == 2 and [t.get("id") for t in tracks] == ids, "wrong actor bindings")
    settings = [node.attrib] + [t.attrib for t in tracks]
    return raw, settings, parse(box, raw, [t.attrib["pattern"] for t in tracks])


def generate(box, out, *, subtitles=None, roles=None, lead_ms=None, modes=None):
    box = box.resolve(strict=True)
    require((box / "bin/ardour9-lua").is_file(), f"missing DAW Lab launcher: {box}")
    target = destination(box, out)
    if subtitles is None:
        require(roles is None and modes is None and lead_ms is None, "subtitle options require --subtitles")
    else:
        roles = ACTORS if roles is None else roles
        modes = ("region", "placeholder") if modes is None else modes
        lead_ms = 2000 if lead_ms is None else lead_ms
        require(type(lead_ms) is int and 0 <= lead_ms <= 30000, "expected --lead-ms 0..30000")
        require(len(roles) == len(modes) == 2 and all(m in MODES for m in modes),
                "expected two roles/modes")
        source = str(subtitles.absolute())
        require(source.isprintable(), "invalid subtitle path")
        raw = read_source(subtitles)
        patterns = [literal(name) for name in roles]
        report = parse(box, raw, patterns)
    with tempfile.TemporaryDirectory(prefix="dub-template-", dir="/tmp") as tmp:
        work = Path(tmp)
        run(box, work, "create")
        path = work / "DubLab/DubLab.ardour"
        require(path.resolve(strict=True).is_relative_to(work), "external session")
        data = path.read_bytes()
        verify_xml(data)
        if subtitles is None:
            run(box, work, "check")
        else:
            data = embed(data, source, raw, patterns, lead_ms, modes)
            path.write_bytes(data)
            # The original document is never mounted into this fresh process.
            # Force Ardour to serialize its loaded Extra XML into a new snapshot.
            run(box, work, "resave")
            saved = work / "DubLab/Checked.ardour"
            require(saved.resolve(strict=True).is_relative_to(work), "external snapshot")
            result = saved.read_bytes()
            verify_xml(result)
            recovered, settings, decoded = inspect_subtitles(box, result)
            expected = ET.fromstring(data).find("Extra/DAWLabSubtitles")
            require(settings == [expected.attrib] + [t.attrib for t in expected.findall("Track")]
                    and raw == recovered and report == decoded, "subtitles changed on reopen")
            print(f"Реплик в проекте {report['total']}, Ника {report['counts'][0]}, Ян {report['counts'][1]}")
        require(path.read_bytes() == data, "reopen rewrote session")

    # Publish only the validated session, never .bak files, profiles or synthetic audio.
    require(destination(box, out) == target, "destination changed")
    target.mkdir(mode=0o700, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix=".dub-", dir=target) as tmp:
        project = Path(tmp) / "DubLab"
        for folder in ("analysis", "dead", "export", "externals", "plugins", "peaks",
                       "interchange/DubLab/audiofiles", "interchange/DubLab/midifiles"):
            (project / folder).mkdir(parents=True)
        (project / "DubLab.ardour").write_bytes(data)
        require(list(target.iterdir()) == [Path(tmp)], "destination no longer empty")
        project.rename(target / "DubLab")
    return target / "DubLab/DubLab.ardour"


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--box", required=True, type=Path, help="unpacked DAW Lab Linux directory")
    parser.add_argument("--out", required=True, type=Path, help="new or empty parent of DubLab/")
    parser.add_argument("--subtitles", type=Path, help="явный локальный ASS или SRT")
    parser.add_argument("--roles", nargs=2, metavar=("ROLE1", "ROLE2"),
                        help="буквальные имена в файле для дорожек Ника и Ян")
    parser.add_argument("--lead-ms", type=int, help="опережение 0..30000 мс, по умолчанию 2000")
    parser.add_argument("--modes", nargs=2, choices=MODES,
                        help="для Ники и Яна по порядку. region — на дорожке, placeholder — "
                             "отдельная полоса, hidden — скрыть. По умолчанию region placeholder")
    args = parser.parse_args()
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    try:
        print(generate(**vars(args)))
    except (OSError, RuntimeError, subprocess.TimeoutExpired, ET.ParseError, KeyError, ValueError) as e:
        sys.exit(f"FAIL: {e}")
