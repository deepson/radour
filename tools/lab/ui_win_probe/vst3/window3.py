# SPDX-License-Identifier: GPL-3.0-or-later
"""Private Xvfb only. Verify scanner identity, GUI feedback and persisted VST3 state."""
import base64
from pathlib import Path
import struct
import subprocess as sp
import sys
import time
import xml.etree.ElementTree as ET

HERE = Path(__file__).resolve().parent
sys.path[:0] = [str(HERE), str(HERE / "fixture"), str(HERE.parent)]
import sequence
from studio_window import SESSION, configure, require, show_editor, x

UID = "71AC5A39327F48C19FE48E105BC2C501"
BUNDLE = "/probe/wrappers/ClickProbe3.vst3"
MODULE = BUNDLE + "/Contents/x86_64-linux/ClickProbe3.so"


def check_cache(cache):
    files = list(cache.glob("*.v3i"))
    require(len(files) == 1, f"unexpected VST3 cache {files}")
    root = ET.parse(files[0]).getroot()
    require(root.tag == "VST3Cache" and root.get("bundle") == BUNDLE and root.get("module") == MODULE,
            f"unexpected VST3 paths {root.attrib}")
    items = root.findall("VST3Info")
    require(len(items) == 1 and items[0].get("uid") == UID and items[0].get("name") == "Lab Click Probe 3",
            f"unexpected scanner identity {[i.attrib for i in items]}")


def decode(raw):
    # This is the fixed two-stream fixture, not a general preset reader.
    require(len(raw) == 128 and struct.unpack_from("<4sI32sQ", raw) == (b"VST3", 1, UID.encode(), 80),
            f"unexpected ClickProbe3 preset header {raw[:48]!r} length={len(raw)}")
    require(struct.unpack_from("<4sI4sQQ4sQQ", raw, 80) == (b"List", 2, b"Comp", 48, 16, b"Cont", 64, 16),
            "unexpected stream directory")
    for pos in (48, 64):
        bits, check = struct.unpack_from("<QQ", raw, pos)
        require(bits ^ check == 0x314b43494c433356, "corrupt V3CLICK1")
    require(raw[48:64] == raw[64:80], "component/controller mismatch")
    gain, = struct.unpack_from("<d", raw, 48)
    require(0 <= gain <= 1, "invalid saved gain")
    return gain


def state(session, initial=False):
    doc = ET.parse(session)
    route = doc.find("./Routes/Route[@name='Windows']")
    require(route is not None, "missing Windows track")
    items = route.findall("Processor[@unique-id]")
    require(len(items) == 1 and items[0].get("unique-id") == UID and items[0].get("type") == "vst3"
            and items[0].get("active") == "1", "wrong or inactive insert")
    insert = items[0]
    ports = insert.findall("vst3/Port")
    chunks = insert.findall("vst3/chunk")
    require(len(ports) == len(chunks) == 1 and ports[0].get("id") == "101", "missing Gain or state")
    gain = decode(base64.b64decode("".join(chunks[0].text.split()), validate=True))
    require(float(ports[0].attrib["value"]) == gain, "Port diverged from saved VST3 state")
    key = f"P-{route.attrib['id']}-{insert.attrib['id']}"
    if initial:
        require(gain == 1., "unexpected initial gain")
        show_editor(doc, key, session)
    return key, gain


def ready(app, percent):
    deadline = time.monotonic() + 45
    last, count, diagnostics = None, 0, 0
    while time.monotonic() < deadline:
        require(app.poll() is None, "Studio exited before UI verification")
        f = sequence.command("sample")
        if diagnostics < 2 and (f or "[plugin_ui]" in x("list")):
            sp.run(["/probe/fixture/observe", "diagnose"], timeout=4)
            diagnostics += 1
        if (f and f.width in (360, 383) and
                (f.height, f.bar, f.red) == (216, sequence.bar_pixels(f.width, percent), 0)):
            count = count + 1 if f == last else 1
            if count >= 5:
                return f
        else:
            count = 0
            x("raise", poll=True)
        last = f
        time.sleep(.09)
    raise RuntimeError(f"No settled GTK editor, expected gain={percent}%, got {last}")


def run(key, position=None, *, external=False):
    phase, percent = ("first", 100) if position is None else ("reopen", 75)
    print(f"GTK START {phase} {key}", flush=True)
    app = sp.Popen(["/studio/start.sh", "-a", "-n", "-P", "-c", "click-probe", SESSION])
    try:
        f = ready(app, percent)
        print(f"GTK READY {phase} bar={f.bar} width={f.width} window={f.x},{f.y} editor={f.left},{f.top}", flush=True)
        maps = Path(f"/proc/{app.pid}/maps").read_text()
        for part in ("/libdummy_audiobackend.so", "/studio/runtime/yabridge/libyabridge-vst3.so", MODULE):
            require(part in maps, f"not mapped by Studio: {part}")
        if position is None:
            sequence.exercise(report=lambda msg: print(msg, flush=True), external=external)
            final = sequence.command("sample")
            require(final and final.window == f.window and final.bar == sequence.bar_pixels(final.width, 75),
                    "wrong final view")
            position = (final.x, final.y, final.left, final.top)
            x("save")
            for _ in range(120):
                time.sleep(.1)
                require(app.poll() is None, "Studio stopped before save")
                if state(SESSION) == (key, .75):
                    break
            else:
                raise RuntimeError(f"Gain not persisted: {state(SESSION)}")
        else:
            require((f.x, f.y, f.left, f.top) == position, f"window not restored to {position}")
        require(state(SESSION) == (key, .75), "unexpected saved state")
        print(f"GTK STATE {phase} {key} Port=0.75 Comp=0.75 Cont=0.75", flush=True)
        x("quit")
        require(app.wait(timeout=25) == 0 and state(SESSION) == (key, .75), "dirty exit")
        print(f"GTK DONE {phase}", flush=True)
        return position
    finally:
        if app.poll() is None:
            sp.run(["/probe/fixture/observe", "diagnose"], timeout=4)
            print(x("list"), flush=True)
            app.terminate()
            app.wait(timeout=6)


def main():
    require(__file__ == "/probe/window3.py", "private bwrap only")
    configure()
    check_cache(Path("/profile/cache/dawlab9/vst"))
    lua = ["/studio/bin/ardour9-lua", "--", "/probe/create.lua"]
    sp.run([*lua, "create", UID], check=True, timeout=45)
    key, _ = state(SESSION, True)
    require(sys.argv[1:] in ([], ["--external-resize"]), "unknown GTK input")
    position = run(key, external=bool(sys.argv[1:]))
    run(key, position)
    sp.run([*lua, "verify", UID], check=True, timeout=45)
    print("PASS Studio ClickProbe3 move, resize, state, reopen and Lua readback", flush=True)


if __name__ == "__main__":
    main()
