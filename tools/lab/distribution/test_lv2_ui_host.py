# SPDX-License-Identifier: GPL-3.0-or-later
"""Native DAW Lab window restoration test, invoked inside bwrap only."""
import os
from pathlib import Path
import subprocess as sp
import sys
import time
import xml.etree.ElementTree as ET

LIB = Path("/host/lib/ardour9")
SESSION = Path("/work/Test/Test.ardour")


def make_session(cases):
    config = Path.home() / ".config/dawlab9"
    config.mkdir(parents=True)
    (config / ".a9").touch()
    (config / ".nevernag").touch()
    (config / "instant.xml").write_text("<instant><no-memory-warning/></instant>")
    (config / "config").write_text("""<Ardour>
<Config><Option name="hide-dummy-backend" value="0"/></Config>
<Extra><AudioMIDISetup><EngineStates>
<State backend="None (Dummy)" driver="Normal Speed" device="Silence" input-device="" output-device=""
 sample-rate="48000" buffer-size="1024" n-periods="0" input-latency="0" output-latency="0"
 active="1" use-buffered-io="0" midi-option="1 in, 1 out, Silence" lru="1"><MIDIDevices/></State>
</EngineStates></AudioMIDISetup></Extra></Ardour>""")
    sp.run([LIB / "utils/dawlab9-new_session", "-m", "2", "-s", "48000", SESSION.parent],
           check=True, timeout=10)
    script = Path("/work/prepare.lua")
    script.write_text("""
assert(load_session("/work/Test", "Test"))
local order = ARDOUR.PresentationInfo.max_order
for i=1,#arg,2 do
    local t=Session:new_audio_track(2,2,ARDOUR.RouteGroup(),1,arg[i],order,ARDOUR.TrackMode.Normal,true):front()
    local p=ARDOUR.LuaAPI.new_plugin(Session,arg[i+1],ARDOUR.PluginType.LV2,"")
    assert(not p:isnil(), arg[i+1])
    t:add_processor_by_index(p,0,nil,true)
end
assert(Session:save_state("")==0)
close_session()
""")
    requests = {}
    for family, uri, mode, _ in cases:
        requests["generic-" + family] = (uri, False)
        # No mixing of system GTK2 editor code into the YTK process.
        if mode != "gtk2-helper":
            requests["vendor-" + family] = (uri, True)
    args = [arg for name, (uri, _) in requests.items() for arg in (name, uri)]
    sp.run([LIB / "luasession", script, *args], check=True, timeout=15)
    doc = ET.parse(SESSION)
    extra = doc.find("Extra")
    if extra is None:
        extra = ET.SubElement(doc.getroot(), "Extra")
    ui = extra.find("UI")
    if ui is None:
        ui = ET.SubElement(extra, "UI")
    for name, (uri, vendor) in requests.items():
        route = doc.find(f"Routes/Route[@name='{name}']")
        if route is None:
            raise RuntimeError(f"libardour did not save {name}")
        plugin = route.find(f"Processor[@unique-id='{uri}']")
        if plugin is None:
            raise RuntimeError(f"missing LV2 insert {uri}")
        ET.SubElement(ui, "Window", {"name": f"P-{route.get('id')}-{plugin.get('id')}",
                                    "visible": "1", "custom-ui": str(int(vendor))})
    doc.write(SESSION, encoding="utf-8")
    return requests


def check(app, log, cases, requests):
    modes = {family: (mode, bundle) for family, _, mode, bundle in cases}
    expected = {}
    failed = []
    optional = set()
    no_bridge = modes.get("lsp", (None,))[0] == "missing-bridge"
    external = modes.get("eq10q", (None,))[0] == "external"
    for name, (_, vendor) in requests.items():
        mode, bundle = modes[name.split("-")[1]]
        if vendor and mode == "external":
            continue  # the worker owns its own top level, DAW Lab should not open Generic
        if vendor and mode in ("missing-binary", "require-generic"):
            failed.append(bundle)
            if mode == "missing-binary":
                optional.add(name)  # allow pre-fix hosts in the original diagnostic mode
        expected[name] = "custom" if vendor and mode == "mapped" else "generic"

    stable = 0
    for _ in range(90):
        time.sleep(.15)
        if app.poll() is not None:
            raise RuntimeError(f"DAW Lab exited early ({app.returncode})")
        status = sp.check_output(["/probe", "--windows"], text=True, timeout=3)
        seen = {}
        for line in status.splitlines():
            track, wm, size = line.split("\t")
            if not wm or min(map(int, size.split("x"))) < 40:
                continue  # GTK can still be allocating the widget.
            if track in seen:
                raise RuntimeError(f"invalid plugin window {line}")
            seen[track] = "generic" if wm == "ardour_plugin_editor" else "custom"
        errors = log.read_text(errors="replace").splitlines()
        missing = [line for line in errors if "Unable to open UI library" in line]
        bridge_errors = [line for line in errors if "Failed to open module" in line]
        ack = [line for line in errors if "LV2_TEST_GTK_GAIN_OK pid=" in line]
        required = {key: value for key, value in expected.items() if key not in optional or key in seen}
        if (bool(bridge_errors) == no_bridge and bool(ack) == external and
                seen == required and len(status.splitlines()) == len(required) and
                all(any(f"/{bundle}/" in line for line in missing) for bundle in failed)):
            stable += 1
            if stable >= 3:
                break
        else:
            stable = 0
    else:
        raise RuntimeError(f"expected {expected}, failures {failed}, observed {seen}, errors {missing}")
    if any(not any(f"/{b}/" in line for b in failed) for line in missing):
        raise RuntimeError(f"unexpected UI errors: {missing}")
    sizes = {track: size for track, _, size in (line.split("\t") for line in status.splitlines())}
    for family, (mode, _) in modes.items():
        if (mode in ("require-generic", "missing-bridge") and
                sizes["vendor-" + family] != sizes["generic-" + family]):
            raise RuntimeError(f"fallback size differs from explicit Generic Controls: {sizes}")
    libs = Path(f"/proc/{app.pid}/maps").read_text()
    modules = ["libdummy_audiobackend.so"]
    if external:
        modules.append("test-external.so")
        if "/libgtk-x11-2.0.so" in libs or int(ack[0].split("pid=")[-1]) == app.pid:
            raise RuntimeError("GTK2 must be isolated from the YTK host")
        print("PASS  separate GTK2 slider -> EQ10Q output_gain -> worker", flush=True)
    elif not no_bridge:
        modules.extend(("libsuil_x11_in_gtk2.so", "lsp-plugins-lv2ui.so"))
    elif "/libsuil_x11_in_gtk2.so" in libs:
        raise RuntimeError("unexpected Suil wrapper in missing-bridge test")
    for module in modules:
        if "/" + module not in libs:
            raise RuntimeError("native host did not load " + module)
    print("PASS  Dummy window request -> visible editor (WM_CLASS and size)", flush=True)
    print(status, end="", flush=True)
    for line in sorted(set(missing + bridge_errors)):
        print("Observed", line, flush=True)
    if external:
        sp.run(["/probe", "--save"], check=True, timeout=3)
        time.sleep(.6)
    sp.run(["/probe", "--quit"], check=True, timeout=3)
    if app.wait(timeout=12) != 0:
        raise RuntimeError("DAW Lab shutdown failed")
    print("PASS  clean shutdown", flush=True)


def main():
    if (str(Path(__file__)) != "/host.py" or os.getenv("DAWLAB_LV2_SANDBOX") != "1" or
            Path.cwd() != Path("/work") or not os.getenv("DISPLAY", "").startswith(":")):
        raise RuntimeError("requires private bwrap/Xvfb")
    cases = list(zip(*[iter(sys.argv[1:])] * 4))
    requests = make_session(cases)
    binary = max(LIB.glob("ardour-9.[0-9]*"), key=lambda p: tuple(map(int, p.name[7:].split("."))))
    log = Path("/work/editor.log")
    with log.open("wb") as stream:
        app = sp.Popen([binary, "-a", "-n", "-P", "-c", "lv2-probe", SESSION],
                       stdout=stream, stderr=stream)
        try:
            check(app, log, cases, requests)
        except Exception:
            print(log.read_text(errors="replace")[-2000:], file=sys.stderr)
            raise
        finally:
            if app.poll() is None:
                app.terminate()
                app.wait(timeout=5)


if __name__ == "__main__":
    main()
