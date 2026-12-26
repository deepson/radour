# SPDX-License-Identifier: GPL-3.0-or-later
"""Inside the private Studio namespace only. Observe GTK, pixels and saved VST chunks."""
import base64
from collections import namedtuple
import json
import os
from pathlib import Path
import struct
import subprocess as sp
import time
import xml.etree.ElementTree as ET

SESSION = Path("/profile/test/Test/Test.ardour")
UID = str(0x4c436b31)
Frame = namedtuple("Frame", "window x y left top bar pulse red mx my")


def require(ok, why):
    if not ok:
        raise RuntimeError(why)


def x(*args, poll=False):
    result = sp.run(["/probe/x11", *map(str, args)], text=True, stdout=sp.PIPE, timeout=4)
    if poll and result.returncode == 4:
        return None
    result.check_returncode()
    return result.stdout.strip()


def stable(app, expected, timeout=5):
    deadline = time.monotonic() + timeout
    last = None
    n = 0
    while time.monotonic() < deadline:
        require(app.poll() is None, "Studio exited before UI verification")
        row = x("sample", poll=True)
        if row:
            frame = Frame(*map(int, row.split()))
            n = n + 1 if frame == last else 1
            last = frame
            if n >= 5 and expected(frame):
                return frame
        else:
            x("raise", poll=True)
            n = 0
        time.sleep(.085)
    raise RuntimeError(f"Unsettled or incorrect GTK editor. Last frame {last}")


def click(app, before, dx, dy, percent):
    x("click", dx, dy)
    after = stable(app, lambda f: f.pulse != before.pulse)
    print(f"CLICK window={after.x},{after.y} editor={after.left},{after.top} sent={dx},{dy} "
          f"received={after.mx},{after.my} pixels={after.red} bar={after.bar}", flush=True)
    require(before.window == after.window and after.red == 25 and (after.mx, after.my) == (dx, dy),
            "Coordinates received by Win32 do not match XTest")
    require(after.bar == 272 * percent // 100, "Displayed gain did not change as requested")
    return after


def descendants(parent, proc):
    """Independent host check using only the Studio subtree in our PID namespace."""
    hosts = []
    todo = [parent]
    seen = set()
    while todo:
        pid = todo.pop()
        if pid in seen:
            continue
        seen.add(pid)
        require(len(seen) <= 64, "unexpected size of private process tree")
        folder = proc / str(pid)
        try:
            for entry in (folder / "task").glob("*/children"):
                try:
                    todo.extend(map(int, entry.read_text().split()))
                except FileNotFoundError:
                    pass
            if pid != parent:
                lines = (folder / "maps").read_text(errors="replace").splitlines()
                if any(" r-xp " in line and line.endswith("/studio/runtime/yabridge/yabridge-host.exe.so")
                       for line in lines):
                    hosts.append((pid, any(line.endswith("/probe/fixture/ClickProbe.dll") for line in lines)))
        except ProcessLookupError:
            pass
        except FileNotFoundError:
            pass
    return sorted(hosts)


def snapshot(app):
    def wait(op):
        deadline = time.monotonic() + 8
        while time.monotonic() < deadline:
            require(app.poll() is None, "Studio exited during RT inspection")
            value = x(op, poll=True)
            if value is not None:
                return value
            time.sleep(.15)
        raise RuntimeError(f"RT inspector timed out at {op}")

    before = descendants(app.pid, Path("/proc"))
    x("rt-hosts")
    wait("rt-open")
    data = json.loads(wait("rt-copy"))
    after = descendants(app.pid, Path("/proc"))
    print(f"RT HOSTS before={len(before)} after={len(after)} stable={int(before == after)} "
          f"dll_maps={sum(mapped for _, mapped in after)}", flush=True)
    print("RT JSON " + json.dumps(data, separators=(",", ":"), allow_nan=False), flush=True)
    for title in ("Звук и работа в реальном времени", "Запуск плагинов"):
        x("rt-close")
        for _ in range(50):
            time.sleep(.05)
            if title not in x("list"):
                break
        else:
            raise RuntimeError("RT inspector or plugin preferences stayed open")
    require(not Path("/profile/config/dawlab9/plugin-hosts.ini").exists(), "RT probe saved host policy")


def state(session, initial=False):
    doc = ET.parse(session)
    route = doc.find("./Routes/Route[@name='Windows']")
    require(route is not None, "missing Windows track")
    items = route.findall(f"Processor[@unique-id='{UID}']")
    require(len(items) == 1, "missing or duplicated LCk1 insert")
    insert = items[0]
    chunk = insert.find(".//chunk")
    require(chunk is not None and chunk.text, "missing LCk1 state")
    raw = base64.b64decode("".join(chunk.text.split()), validate=True)
    tag, bits, inverted = struct.unpack("<III", raw)
    require(tag == 0x31434c44 and bits ^ inverted == 0xffffffff, "corrupt DLC1 state")
    gain, = struct.unpack_from("<f", raw, 4)
    key = f"P-{route.attrib['id']}-{insert.attrib['id']}"
    if initial:
        require(gain == 1., "unexpected initial gain")
        show_editor(doc, key, session)
    return key, gain


def show_editor(doc, key, session):
    ui = doc.getroot()
    for name in ("Extra", "UI"):
        child = ui.find(name)
        ui = ET.SubElement(ui, name) if child is None else child
    require(ui.find(f"Window[@name='{key}']") is None, "pre-existing window state")
    ET.SubElement(ui, "Window", {"name": key, "visible": "1", "custom-ui": "1",
                                 "x-off": "213", "y-off": "147"})
    doc.write(session, encoding="utf-8")


def run(key, reopen):
    phase, percent = ("reopen", 50) if reopen else ("first", 100)
    print(f"GTK START {phase} {key}", flush=True)
    inspect = not reopen and os.getenv("LAB_RT_SNAPSHOT") == "1"
    env = dict(os.environ, LC_ALL="ru_RU.UTF-8") if inspect else None
    app = sp.Popen(["/studio/start.sh", "-a", "-n", "-P", "-c", "click-probe", SESSION], env=env)
    try:
        first = stable(app, lambda f: f.bar == 272 * percent // 100 and not f.red, 45)
        print(f"GTK READY {phase} {first}", flush=True)
        maps = Path(f"/proc/{app.pid}/maps").read_text()
        for part in ("/libdummy_audiobackend.so", "/studio/runtime/yabridge/libyabridge-vst2.so",
                     "/probe/wrappers/ClickProbe.so"):
            require(part in maps, f"not mapped by Studio: {part}")
        current = click(app, first, 74, 64, 25)
        # Repeated input must flip the Win32 pulse even with unchanged gain.
        current = click(app, current, 74, 64, 25)
        x("click", 180, 70)
        require(stable(app, lambda f: True) == current, "empty area changed state")
        x("move")
        moved = stable(app, lambda f: f.x != current.x and f.y != current.y)
        require(moved.window == first.window and moved.left - current.left == moved.x - current.x
                and moved.top - current.top == moved.y - current.y and moved.bar == 68,
                "Win32 child did not follow GTK")
        gain = .75 if reopen else .5
        click(app, moved, 74 if reopen else 286, 152 if reopen else 64, int(gain * 100))
        x("save")
        for _ in range(120):
            time.sleep(.1)
            require(app.poll() is None, "Studio stopped before save")
            if state(SESSION) == (key, gain):
                break
        else:
            raise RuntimeError(f"Save did not persist {gain}, got {state(SESSION)}")
        print(f"GTK SAVED {phase} {key} {gain}", flush=True)
        if inspect:
            snapshot(app)
        x("quit")
        require(app.wait(timeout=25) == 0 and state(SESSION) == (key, gain), "dirty exit")
        print(f"GTK DONE {phase}", flush=True)
    finally:
        if app.poll() is None:
            print(x("list"), flush=True)
            app.terminate()
            app.wait(timeout=6)


def configure():
    require(__file__ in ("/probe/window.py", "/probe/studio_window.py") and os.getenv("DISPLAY") == ":3"
            and os.getenv("LAB_CLICK_XVFB") == "studio" and os.getenv("HOME") == "/profile"
            and os.getenv("WINEPREFIX") == "/profile/wine" and Path("/profile/private-xvfb").is_file()
            and not Path("/dev/snd").exists(), "private bwrap only")
    cfg = Path("/profile/config/dawlab9")
    cfg.mkdir(parents=True, exist_ok=True)
    for name in (".a9", ".nevernag"):
        (cfg / name).touch()
    geometry = '<Main x="0" y="0" w="1920" h="1080" current-tab="editor"/>' if os.getenv("LAB_RT_SNAPSHOT") else ""
    (cfg / "instant.xml").write_text(f"<instant><no-memory-warning/>{geometry}</instant>")
    (cfg / "config").write_text("""<Ardour>
<Config><Option name="hide-dummy-backend" value="0"/></Config>
<Extra><AudioMIDISetup><EngineStates>
<State backend="None (Dummy)" driver="Normal Speed" device="Silence" input-device="" output-device=""
 sample-rate="48000" buffer-size="1024" n-periods="0" input-latency="0" output-latency="0"
 active="1" use-buffered-io="0" midi-option="1 in, 1 out, Silence" lru="1"><MIDIDevices/></State>
</EngineStates></AudioMIDISetup></Extra></Ardour>""")


def main():
    configure()
    lua = ["/studio/bin/ardour9-lua", "--", "/probe/create.lua"]
    sp.run([*lua, "create"], check=True, timeout=45)
    key, _ = state(SESSION, True)
    run(key, False)
    run(key, True)
    sp.run([*lua, "verify"], check=True, timeout=45)
    print("PASS Studio LCk1 first, move, save, reopen and independent Lua readback", flush=True)


if __name__ == "__main__":
    main()
