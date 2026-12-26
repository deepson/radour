#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Round-trip missing and policy-blocked I/O plugins alongside live LV2s on Dummy."""
import argparse
import base64
import os
from pathlib import Path
import subprocess
import tempfile
import uuid
import xml.etree.ElementTree as ET

COMP = "urn:ardour:a-comp"
DELAY = "urn:ardour:a-delay"
LUA = """
assert(load_session("/test/IO", arg[1]), "open " .. arg[1])
assert(Session:save_state(arg[2]) == 0, "save " .. arg[2])
close_session()
print("IO_OK " .. arg[2])
"""


def signature(node):
    # XML attribute order and indentation may change, child order and text may not.
    def content(text):
        return text if text and text.strip() else ""
    return (node.tag, dict(node.attrib), content(node.text),
            [(signature(child), content(child.tail)) for child in node])


def insert(tree, index, uri, name, pre, kind="lv2"):
    root = tree.getroot()
    ident = str(int(root.get("id-counter")) + 1)
    root.set("id-counter", ident)
    plug = ET.Element("IOPlug", {"type": kind, "unique-id": uri, "id": ident,
                                "name": name, "pre": str(int(pre))})
    tree.find("IOPlugins").insert(index, plug)
    return plug


def check(studio):
    if __file__ != "/unknown.py" or Path.cwd() != Path("/test") or os.getenv("HOME") != "/test/home":
        raise RuntimeError("Requires the private test environment")
    session = Path("/test/IO")
    lua = Path("/test/roundtrip.lua")
    lua.write_text(LUA)

    def invoke(tool, *args):
        p = subprocess.run([studio / "bin" / tool, *args], stdout=subprocess.PIPE,
                           stderr=subprocess.STDOUT, timeout=30, encoding="utf-8", errors="replace")
        if p.returncode or "has no trash collector" in p.stdout:
            raise RuntimeError(f"{tool} exited {p.returncode}\n{p.stdout}")
        return p.stdout

    def resave(source, target, blocked=False):
        log = invoke("ardour9-lua", "--", lua, source, target)
        Path(target + ".log").write_text(log)
        denial = f"DAW Lab [BridgeUnavailable] LV2 {COMP}"
        if f"IO_OK {target}" not in log or (denial in log) != blocked:
            raise AssertionError(f"{source} -> {target}, blocked={blocked}\n{log}")
        return ET.parse(session / f"{target}.ardour")

    invoke("dawlab9-new_session", "-m", "2", "-s", "48000", session)
    path = session / "IO.ardour"
    seed = ET.parse(path)
    assert len(seed.find("IOPlugins")) == 0
    params = {}
    for i, (uri, name, symbol, value) in enumerate([
            (DELAY, "Delay A", "time", 225.25),
            (COMP, "Compressor", "thr", -23.5),
            (DELAY, "Delay B", "time", 712.5)]):
        item = insert(seed, i, uri, name, i != 2)
        ET.SubElement(ET.SubElement(item, "lv2"), "Port", symbol=symbol, value=str(value))
        params[item.get("id")] = symbol, value
    seed.write(path, encoding="utf-8")

    def live(node):
        # A real load expands the one-port fixture to native controls and ports.
        symbol, value = params[node.get("id")]
        assert float(node.find(f"lv2/Port[@symbol='{symbol}']").get("value")) == value
        assert node.find("Controllable") is not None
        assert {io.get("direction") for io in node.findall("IO")} == {"Input", "Output"}
        assert node.get("opaque-test") is None

    native = resave("IO", "Native")
    items = native.find("IOPlugins")
    assert [n.get("id") for n in items] == list(params)
    for node in items:
        live(node)
    active = {item.get("id"): signature(item) for item in items}
    print("PASS  two live ACE Delays and ACE Compressor with distinct IDs and values", flush=True)

    # This marker survives while the compressor is opaque, and is dropped by
    # IOPlug::get_state when the real plugin can load again.
    items[1].set("opaque-test", "blocked")
    for i in (0, 2, 4, 6):
        item = insert(native, i, "urn:dawlab:missing", f"Неизвестный {i} & «I/O»", i < 4,
                      "future-format" if i == 2 else "lv2")
        item.set("opaque-test", f"field-{i}")
        data = ET.SubElement(item, "VendorState", version="99")
        ET.SubElement(data, "Blob", encoding="base64").text = "AQIDAP8="
        ET.SubElement(data, "Text").text = f"  Дубль {i} <L> & <R>\nстрока 2  "
        port = ET.SubElement(ET.SubElement(item, "IO", direction="Input"), "Port", type="audio")
        for side in ("left", "right"):
            ET.SubElement(port, "Connection", other=f"dummy:{side}-{i}")
    native.write(session / "Mixed.ardour", encoding="utf-8")
    expected = [n.get("id") for n in items]
    assert len(set(expected)) == len(expected) == 7

    ini = Path("/test/config/dawlab9/plugin-hosts.ini")
    ini.parent.mkdir(parents=True, exist_ok=True)
    encoded = base64.b64encode(COMP.encode()).decode()
    ini.write_text(f"[Policy]\nversion=1\ngeneration={uuid.uuid4()}\n\n"
                   "[Defaults]\nhost=Auto\nwine=\nprefix=\ndxvk=false\nvkd3d=false\n\n"
                   f"[Plugin LV2 {encoded}]\nhost=Bridge\n")
    source = "Mixed"
    for target in ("Blocked", "BlockedAgain", "Restored", "RestoredAgain"):
        if target == "Restored":
            ini.unlink()
        blocked = ini.exists()
        tree = resave(source, target, blocked)
        group, = tree.findall("IOPlugins")
        actual = [n.get("id") for n in group]
        assert actual == expected, f"{target}: I/O order or count changed: expected {expected}, got {actual}"
        for original, saved in zip(items, group):
            ident = original.get("id")
            if ident in active and not (blocked and original.get("unique-id") == COMP):
                live(saved)
                state = active[ident]
            else:
                state = signature(original)
            assert signature(saved) == state, (target, state, signature(saved))
        print(f"PASS  {target} exact missing state, live values and order {actual}", flush=True)
        source = target

    # Also exercise a save with no live I/O processors to drive the merge.
    for node in list(items):
        if node.get("id") in params:
            items.remove(node)
    native.write(session / "OnlyMissing.ardour", encoding="utf-8")
    saved, = resave("OnlyMissing", "StillMissing").findall("IOPlugins")
    assert signature(saved) == signature(items), "Dropped or changed the all-missing group"
    print("PASS  complete all-missing I/O group")


def isolated(studio, work):
    lib = studio / "lib/ardour9"
    cmd = ["bwrap", "--die-with-parent", "--unshare-net", "--unshare-pid", "--new-session",
           "--clearenv", "--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp", "--tmpfs", "/run"]
    for folder in ("/usr", "/etc", "/bin", "/lib", "/lib64"):
        if Path(folder).exists():
            cmd += ["--ro-bind", folder, folder]
    cmd += ["--ro-bind", studio, studio, "--tmpfs", lib / "backends", "--tmpfs", lib / "LV2"]
    for item in ("backends/libdummy_audiobackend.so", "LV2/a-comp.lv2", "LV2/a-delay.lv2",
                 "LV2/reasonablesynth.lv2"):
        cmd += ["--ro-bind", lib / item, lib / item]
    cmd += ["--bind", work, "/test", "--chdir", "/test", "--ro-bind", Path(__file__).resolve(), "/unknown.py"]
    env = {"HOME": "home", "XDG_CONFIG_HOME": "config", "XDG_CACHE_HOME": "cache",
           "XDG_DATA_HOME": "data", "XDG_STATE_HOME": "state", "XDG_RUNTIME_DIR": "runtime"}
    for key, name in env.items():
        (work / name).mkdir(mode=0o700)
        cmd += ["--setenv", key, "/test/" + name]
    (work / "empty").mkdir()
    for key in ("LV2_PATH", "LADSPA_PATH", "LXVST_PATH", "VST_PATH", "VST3_PATH"):
        cmd += ["--setenv", key, "/test/empty"]
    cmd += ["--setenv", "PATH", "/usr/bin:/bin", "--setenv", "LC_ALL", "C.UTF-8",
            "--setenv", "ARDOUR_BACKEND_PATH", lib / "backends",
            "python3", "-B", "/unknown.py", "--inside", studio]
    subprocess.run(cmd, check=True, timeout=200)


if __name__ == "__main__":
    root = Path(__file__).resolve().parents[2] if __file__ != "/unknown.py" else Path("/")
    default = root / "local/Studio" if (root / "local/Studio/start.sh").is_file() else root.parent / "Studio"
    parser = argparse.ArgumentParser(description=__doc__)
    if not __debug__:
        parser.error("Assertions required")
    parser.add_argument("--inside", action="store_true", help=argparse.SUPPRESS)
    parser.add_argument("--keep", type=Path, help="New directory for synthetic XML and logs")
    parser.add_argument("studio", type=Path, nargs="?", default=default)
    args = parser.parse_args()
    if args.inside:
        check(args.studio)
    elif args.keep:
        args.keep.mkdir(mode=0o700)
        isolated(args.studio.resolve(), args.keep.resolve())
    else:
        with tempfile.TemporaryDirectory(prefix="unknown-io-") as work:
            isolated(args.studio.resolve(), Path(work))
