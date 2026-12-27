# SPDX-License-Identifier: GPL-3.0-or-later
"""HOST-05/06/15, AUTO-04, PIN-01. Synthetic Win32 plugins, private X and JACK.
Run with --gpui local/GPUI from the same configured tree. No system Wine prefix.
"""
import argparse
import array
import ctypes as c
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess as sp
import sys
import tempfile
import time
import xml.etree.ElementTree as ET

HERE = Path(__file__).resolve().parent
KIT = "DAW-Lab-Linux-67"


def run_fixture():
    from test_overdub import CONFIG
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--gpui", type=Path, required=True)
    parser.add_argument("--xbin", type=Path, help="Directory with Xvfb (default: bundled host or system PATH)")
    parser.add_argument("--wine", type=Path, help="private Wine root with bin/wine and bin/wineserver")
    parser.add_argument("--studio", type=Path, help="matching Ardour installation containing lib/ardour9 scanners")
    parser.add_argument("--screens", type=Path)
    parser.add_argument("--engine-root", type=Path, help="Checkout with configured libardour and its share tree")
    parser.add_argument("--discover-only", action="store_true", help="stop before activation or running plugins")
    parser.add_argument("--quarantine", action="store_true", help="exercise scanner crash, timeout and retry")
    parser.add_argument("--runtime-profiles", action="store_true", help="test a private Wine tree and a mock Proton layout")
    parser.add_argument("--embedded", action="store_true", help="Drive the real editors through the channel surface")
    parser.add_argument("--external", action="store_true", help="Switch from a populated catalog to an existing Wine prefix")
    parser.add_argument("--journey", action="store_true", help="cue, take, room, key send, VST failure and recovery in one project")
    parser.add_argument("--ui-fault", action="store_true", help="check GPUI warning and save after losing VST2")
    parser.add_argument("--quantum", type=int, default=512, choices=(64, 128, 256, 512, 1024),
                        help="private JACK quantum for --faults (default 512)")
    parser.add_argument("--faults", choices=["dry", "native", "native-late", "all", "v2-crash", "v2-hang", "v3-crash",
                                              "v3-hang", "v3-late", "group", "group-crash", "group-hang",
                                              "exceptions"],
                        help="exercise capture and export directly in libardour")
    parser.add_argument("--dry-takes", type=int, help="1–20 independent control takes for --faults dry")
    opt = parser.parse_args()
    if opt.dry_takes is not None and (opt.faults != "dry" or not 1 <= opt.dry_takes <= 20):
        parser.error("--dry-takes needs --faults dry and a count in [1,20]")
    if opt.runtime_profiles and (opt.quarantine or opt.embedded or opt.external or opt.faults or opt.discover_only or opt.journey):
        parser.error("--runtime-profiles runs separately")
    if opt.quarantine and (opt.embedded or opt.external or opt.faults or opt.discover_only or opt.journey):
        parser.error("--quarantine runs separately in its own prefix")
    if opt.journey:
        if opt.external:
            parser.error("--journey uses the prepared private Wine profile")
        opt.ui_fault = True
    if opt.ui_fault and (not opt.embedded or opt.discover_only):
        parser.error("--ui-fault requires --embedded")
    if opt.faults and (opt.embedded or opt.external or opt.discover_only):
        parser.error("run --faults separately from GUI checks")
    if not opt.faults and opt.quantum != 512:
        parser.error("--quantum requires --faults")
    client = opt.gpui.resolve()
    root = (opt.engine_root or HERE.parents[2]).resolve()
    with tempfile.TemporaryDirectory() as tmp:
        folder = Path(tmp)
        windows = opt.faults not in ("dry", "native", "native-late")
        for version in ([2, 3] if windows else []):
            build = HERE.parent / "ui_win_probe"
            if version == 3:
                build /= "vst3"
            sp.run([sys.executable, "-B", build/"build.py", "--out", folder/f"v{version}"], check=True)
        if opt.faults or opt.journey:
            sp.run(["gcc", "-O2", "-Wall", "-Wextra", "-Werror", HERE.parent/"winhost/dry_input.c",
                    "-ljack", "-o", folder/"dry-input"], check=True)
        if opt.quarantine:
            sys.path.insert(0, str(HERE.parent/"winhost"))
            from test_quarantine import build
            build(folder)
        # Only the two generated modules enter the disposable prefixes.
        # Neither the installed kit nor its EXE helpers are mounted.
        wine = opt.wine or client.parent/KIT/"runtime/wine"
        scanners = opt.studio or root/"local/Studio"
        dependencies = [wine/"bin/wine", wine/"bin/wineserver",
                        scanners/"lib/ardour9/ardour-vst-scanner", scanners/"lib/ardour9/ardour-vst3-scanner"]
        for binary in dependencies if windows else []:
            if not binary.is_file():
                raise FileNotFoundError(binary)
        xbin = opt.xbin or (client/"host" if (client/"host/Xvfb").exists() else Path("/usr/bin"))
        host = client/"host"
        if not (host/"Xvfb").exists() and xbin != Path("/usr/bin"):
            # A missing Xvfb mountpoint cannot be created on a read-only bind.
            # Stage a private mirror, preserving the Waf symlinks verbatim.
            host = shutil.copytree(host, folder/"host", symlinks=True)
            shutil.copyfile(xbin/"Xvfb", host/"Xvfb")
            (host/"Xvfb").chmod(0o755)
        (folder/"runtime").mkdir(0o700)
        config = folder/"home/.config/pipewire/pipewire.conf.d"
        config.mkdir(parents=True)
        (config/"test.conf").write_text(CONFIG.replace("QUANTUM", str(opt.quantum)))
        cmd = ["bwrap", "--die-with-parent", "--unshare-net", "--unshare-pid", "--clearenv",
               "--dev", "/dev", "--proc", "/proc", "--tmpfs", "/tmp", "--tmpfs", "/run"]
        mounts = ["/usr", "/etc", "/bin", "/lib", "/lib64"]
        if not (host / "ardour/system_config").is_file():
            mounts.extend([root/"build", root/"share"])
        for path in mounts:
            cmd.extend(["--ro-bind", path, path])
        if windows:
            cmd.extend(["--ro-bind", wine.resolve(), "/kit/"+KIT+"/runtime/wine",
                        "--ro-bind", (scanners/"lib/ardour9").resolve(), "/kit/"+KIT+"/lib/ardour9"])
        if opt.embedded:
            # The compressor UI is distributed separately from the DSP bank.
            # Mount only this kit 67 overlay for the picker thumbnail check.
            bank = Path("share/dawlab/editors/calf/lv2/dawlab-compressor-ui.lv2")
            source = scanners.resolve()/bank
            if source.is_dir():
                gui = source/"libcalflv2gui.so"
                if gui.resolve() != gui or hashlib.sha256(gui.read_bytes()).hexdigest() != (
                        "69ca2fb666f2a8256bc5c3b50628d6ddf3a98af7fcdf0ed6d6a7f7d648630912"):
                    raise ValueError("Unexpected kit 67 compressor UI")
                cmd.extend(["--ro-bind", source, Path("/kit")/KIT/bank])
        for path, target in [(HERE, "/engine"),
                             (xbin.resolve(), "/xbin"), (client/"examples", "/examples"),
                             (host, "/kit/GPUI/host"), (client/"bin", "/kit/GPUI/bin")]:
            cmd.extend(["--ro-bind", path, target])
        if opt.faults or opt.ui_fault or opt.quarantine or opt.runtime_profiles:
            cmd.extend(["--ro-bind", HERE.parent/"winhost", "/winhost"])
        if opt.quarantine:
            cmd.extend(["--setenv", "TEST_QUARANTINE", "1"])
        if opt.faults:
            cmd.extend(["--setenv", "TEST_FAULTS", opt.faults, "--setenv", "TEST_QUANTUM", str(opt.quantum)])
            if opt.dry_takes:
                cmd.extend(["--setenv", "TEST_DRY_TAKES", str(opt.dry_takes)])
        if opt.journey:
            cmd.extend(["--setenv", "TEST_JOURNEY", "1"])
        if opt.ui_fault:
            cmd.extend(["--setenv", "TEST_UI_FAULT", "1"])
        # Exercise the entire path with the old bridge inaccessible.
        for path in [*Path("/usr/bin").glob("yabridge*"), *Path("/usr/lib").glob("libyabridge*.so")]:
            if path.is_file() and not path.is_symlink():
                cmd.extend(["--ro-bind", "/dev/null", path])
        cmd.extend(["--bind", folder, "/test"])
        if opt.runtime_profiles:
            for name in ("Wine", "Proton/files"):
                (folder/name).mkdir(parents=True)
                cmd.extend(["--ro-bind", wine.resolve(), "/test/"+name])
            cmd.extend(["--setenv", "TEST_RUNTIME_PROFILES", "1"])
        cmd.extend(["--setenv", "HOME", "/test/home",
                    "--setenv", "XDG_DATA_HOME", "/test/home/.local/share",
                    # Fixed coordinates exercise the retained classic toolbar.
                    "--setenv", "DAWLAB_CLASSIC_UI", "1",
                    "--setenv", "TEST_DISCOVER", str(int(opt.discover_only)),
                    "--setenv", "TEST_EMBEDDED", str(int(opt.embedded)),
                    "--setenv", "TEST_EXTERNAL", str(int(opt.external)),
                    "--setenv", "XDG_RUNTIME_DIR", "/test/runtime", "--setenv", "LC_ALL", "C.UTF-8",
                    "--setenv", "PATH", "/xbin:/usr/bin:/bin", "--setenv", "USER", "tester",
                    "--setenv", "DISPLAY", ":77", "--chdir", "/test", "--",
                    "dbus-run-session", "bash", "-ec",
                    # The private mount and network namespaces also isolate the X sockets.
                    "Xvfb :77 -screen 0 1680x1050x24 -nolisten tcp >xserver.log 2>&1 & "
                    "pipewire >pw.log 2>&1 & sleep .5; wireplumber >>pw.log 2>&1 & sleep .7; "
                    "exec python3 -Bu /engine/test_windows_gpui.py --private"])
        try:
            sp.run(cmd, check=True, timeout=900 if opt.faults == "all" or opt.journey else 300)
        finally:
            if opt.screens:
                opt.screens.mkdir(parents=True, exist_ok=True)
                for image in folder.glob("*.png"):
                    shutil.copyfile(image, opt.screens/image.name)


def verify_render(source, wet, prefix, *, preserve_graph=False):
    from test_live import Peer
    target = Path(tempfile.mkdtemp())/"Studio"
    shutil.copytree(source.parent, target)
    f = target/source.name
    if not wet:
        xml = ET.parse(f)
        master = xml.find('Routes/Route[@name="Master"]')
        for child in list(master):
            if child.tag == "Processor" and child.get("type") in ("lxvst", "vst3"):
                if preserve_graph:
                    # Removing both Windows processors also changes the cold
                    # export's settling period. ACE Reverb is stateful, so
                    # compare its first sample with an identical graph.
                    child.set("active", "0")
                else:
                    master.remove(child)
        xml.write(f, encoding="utf-8")
    p = Peer.__new__(Peer)
    p.p = sp.Popen(["/kit/GPUI/host/dawlab-engine", f, "--verify"], stdin=sp.PIPE, stdout=sp.PIPE,
                   env=dict(os.environ, DAWLAB_WINDOWS_DATA_HOME=os.environ["XDG_DATA_HOME"],
                            DAWLAB_GPUI_PINNED_PREFIX=str(prefix)))
    p.n = p.rev = 0
    p.token = ""
    p.call("hello")
    p.call("session.open_render_copy")
    fx = [s for r in p.call("music.snapshot")["console"] for s in r["slots"] if s["windows"]]
    assert [s["controls"][0]["value"] for s in fx] == ([.25, .5] if wet or preserve_graph else [])
    if preserve_graph and not wet:
        assert all(not slot["enabled"] for slot in fx), fx
    job = p.call("export.start", dict(start=0, end=768000, format="wav", bits=32, normalize=False,
                                      dither=False, peak=-1., label="Bridge", routes=[]))
    while job["state"] == "running":
        time.sleep(.025)
        job = p.call("export.poll")
    assert job["state"] == "finished", job
    p.close()
    return array.array("f", sp.check_output(["ffmpeg", "-loglevel", "error", "-i",
        target/"export"/job["folder"]/job["files"][0], "-f", "f32le", "-"]))


def private():
    if (HERE != Path("/engine") or Path.cwd() != Path("/test") or Path("/dev/snd").exists()
            or os.environ["HOME"] != "/test/home" or not os.environ["DISPLAY"].startswith(":")):
        raise RuntimeError("Private Xvfb fixture only")
    x = c.CDLL("libX11.so.6")
    xt = c.CDLL("libXtst.so.6")
    x.XOpenDisplay.restype = c.c_void_p
    d = c.c_void_p(x.XOpenDisplay(None))
    assert d

    def move_editor(popup=None):
        children = c.POINTER(c.c_ulong)()
        count, root, parent = c.c_uint(), c.c_ulong(), c.c_ulong()
        assert x.XQueryTree(d, x.XDefaultRootWindow(d), c.byref(root), c.byref(parent),
                            c.byref(children), c.byref(count))
        for i in range(count.value):
            name = c.c_char_p()
            if not x.XFetchName(d, children[i], c.byref(name)):
                continue
            match = (name.value.startswith(b"Radour ") and popup in name.value) if popup else b"Windows VST" in name.value
            x.XFree(name)
            if match:
                top = children[i]
                x.XMoveWindow(d, top, 857, 462)
                if popup:
                    x.XRaiseWindow(d, top)
                    x.XSetInputFocus(d, top, 2, 0)
                x.XFlush(d)
                x.XFree(children)
                time.sleep(.65)
                return top
        raise AssertionError("Windows editor missing")

    def editor_geometry(win, expected, depth=0):
        # Check the X11 parent, socket and bridge container, not just the WM.
        values = [c.c_int() for _ in range(6)]
        root = c.c_ulong()
        assert x.XGetGeometry(d, win, c.byref(root), *[c.byref(v) for v in values])
        actual = (values[2].value, values[3].value)
        assert actual == expected, (depth, actual, expected)
        if depth < 2:
            children = c.POINTER(c.c_ulong)()
            count, parent = c.c_uint(), c.c_ulong()
            assert x.XQueryTree(d, win, c.byref(root), c.byref(parent), c.byref(children), c.byref(count))
            assert count.value >= 1
            child = children[0]
            x.XFree(children)
            editor_geometry(child, expected, depth+1)

    def input_at(x0, y0, double=False, end=None):
        xt.XTestFakeMotionEvent(d, -1, x0, y0, 0)
        x.XFlush(d)
        time.sleep(.12)
        for down in ([1, 0]*2 if double else [1, 0]):
            if not down and end:
                xt.XTestFakeMotionEvent(d, -1, *end, 0)
                x.XFlush(d)
                time.sleep(.18)
            xt.XTestFakeButtonEvent(d, 1, down, 0)
            x.XFlush(d)
            time.sleep(.06)
        time.sleep(.27)

    def key(name, down):
        code = x.XKeysymToKeycode(d, x.XStringToKeysym(name.encode()))
        xt.XTestFakeKeyEvent(d, code, down, 0)
        x.XFlush(d)
        time.sleep(.16)

    def shot(name):
        time.sleep(.25)
        sp.run(["magick", "import", "-window", "root", name+".png"], check=True)

    def wait(check, timeout=8):
        limit = time.monotonic()+timeout
        while not check():
            if time.monotonic() > limit:
                shot("failure")
                raise TimeoutError(check)
            time.sleep(.35)

    inline = os.environ["TEST_EMBEDDED"] == "1"
    external = os.environ["TEST_EXTERNAL"] == "1"
    kit = Path("/kit")/KIT
    helper = Path("/kit/GPUI/host/dawlab-windows")
    assert not (kit/"runtime/yabridge").exists() or not list((kit/"runtime/yabridge").iterdir())
    directory = Path(os.environ["XDG_DATA_HOME"])/"dawlab9/windows"
    default = directory/"default/pfx"
    prefix = Path.home()/".wine" if external else default
    def seed(target, dpi):
        # The external HOME is also inside /test and begins empty.
        assert target.is_relative_to(Path("/test")) and not target.exists()
        target.parent.mkdir(parents=True, exist_ok=True)
        wine = kit/"runtime/wine/bin"
        env = dict(os.environ, WINEPREFIX=str(target), WINEDEBUG="-all",
                   WINELOADER=str(wine/"wine"), WINESERVER=str(wine/"wineserver"),
                   WINEDLLOVERRIDES="mscoree,mshtml=;winemenubuilder.exe=",
                   PATH=f"{wine}:/usr/bin:/bin")
        sp.run([wine/"wine", "wineboot.exe", "-i"], env=env, check=True, timeout=60)
        if dpi != 96:
            sp.run([wine/"wine", "reg", "add", r"HKCU\Control Panel\Desktop", "/v", "LogPixels",
                    "/t", "REG_DWORD", "/d", str(dpi), "/f"], env=env, check=True, timeout=30)
        sp.run([wine/"wineserver", "-w"], env=env, check=True, timeout=30)
        for directory_name, src in [("VstPlugins", "/test/v2/ClickProbe.dll"), ("VST3", "/test/v3/ClickProbe3.vst3")]:
            dest = target/"drive_c"/directory_name
            dest.mkdir(exist_ok=True)
            shutil.copyfile(src, dest/Path(src).name)
        found = json.loads(sp.check_output([helper, "--prefix", target]))
        assert not found["activated"] and found["candidates"] == 2

    if os.environ.get("TEST_FAULTS") not in ("dry", "native", "native-late"):
        seed(default, 96)
    if os.environ.get("TEST_QUARANTINE"):
        sys.path.insert(0, "/winhost")
        from test_quarantine import exercise
        exercise(default, directory, helper)
        return
    if os.environ.get("TEST_RUNTIME_PROFILES"):
        sys.path.insert(0, "/winhost")
        from test_runtime_profiles import exercise
        exercise(default, directory, helper)
        return
    if os.environ["TEST_DISCOVER"] == "1":
        assert not list(directory.glob("gpui-*.json")) and not (directory/"scan").exists()
        print("PASS private Wine prefix, two candidates, no activation")
        return
    if mode := os.environ.get("TEST_FAULTS"):
        sys.path.insert(0, "/winhost")
        from faults import exercise
        exercise(directory, mode)
        return
    if external:
        # Seed the managed catalog with only the VST2 class. Same class in
        # both prefixes exercises wrapper replacement and stable favorite IDs.
        (default/"drive_c/VST3/ClickProbe3.vst3").rename("/test/unused.vst3")
        sp.run([helper, "--sync"], stdout=sp.DEVNULL, check=True)
        selection, = directory.glob("gpui-*.json")
        initial = json.loads(selection.read_bytes())
        assert initial["prefix"] == str(default) and len(initial["keys"]) == 1
        seed(prefix, 144)
        assert not (prefix/".dawlab-wine.json").exists()
    out = Path("/test/exports")
    out.mkdir()
    def start(session, subtitles=False):
        extra = ["--subs", "/examples/Studio.ass"] if subtitles else []
        return sp.Popen(["/kit/GPUI/bin/daw-lab", "--samples", "/examples", "--out", out,
                         "--ardour", session, "--live", "--mcp", *extra],
                        env=dict(os.environ, DAWLAB_HOST_SCREEN="private" if inline else "desktop"),
                        stdin=sp.PIPE, stdout=sp.PIPE, text=True)

    app = start("/examples/Studio/Studio.ardour")
    serial = 0

    def rpc(method, params, notify=False):
        nonlocal serial
        serial += 1
        query = dict(jsonrpc="2.0", method=method, params=params)
        if not notify:
            query["id"] = serial
        print(json.dumps(query), file=app.stdin, flush=True)
        if not notify:
            result = json.loads(app.stdout.readline())
            assert result["id"] == serial
            return result["result"]

    def call(tool, **args):
        r = rpc("tools/call", dict(name=tool, arguments=args))
        assert not r["isError"], r
        return r["structuredContent"]

    def channel(name="Master"):
        return next(r for r in call("console.snapshot")["strips"] if r["name"] == name)

    def windows():
        return [s for s in channel()["slots"] if s["windows"]]

    def connect():
        rpc("initialize", dict(protocolVersion="2025-11-25", capabilities={}, clientInfo=dict(name="live", version="1")))
        rpc("notifications/initialized", {}, True)
        time.sleep(2)

    connect()
    voice = channel("Ника")
    call("workspace.select", route=voice["id"])
    call("workspace.panel", panel="dialogue", enabled=False)
    call("workspace.grid", grid="quarter", snap=False)
    call("workspace.lane", route=voice["id"], height=78, visible=True, narrow=False)
    slot = next(p["id"] for p in voice["slots"] if p["kind"] == "fader")
    addr = dict(route=voice["id"], slot=slot, index=0)
    call("workspace.fx_lane", **addr, enabled=True)
    call("workspace.fx_height", **addr, height=164)

    def curve():
        p = next(p for p in channel("Ника")["slots"] if p["id"] == slot)
        return p["controls"][0]["automation"]["points"]

    region = next(r["id"] for r in call("session.regions")["value"]
                  if r["track"] == voice["id"] and r["start"] == 110400)
    call("clip.step", region=region, at=12000, gain=.25)
    pts = call("clip.snapshot", region=region)["env"]["points"]
    assert pts[1:3] == [[11999, pts[0][1]], [12000, .25]], pts
    call("edit.undo")
    call("clip.fx_insert", region=region, uri="urn:ardour:a-eq")
    def local_fx():
        return call("clip.fx_list", region=region)["chain"][0]
    call("clip.fx_curve_step", region=region, slot=local_fx()["id"], index=16, at=12000, value=.25)
    pts = next(c["automation"]["points"] for c in local_fx()["controls"] if c["index"] == 16)
    assert [p[0] for p in pts[1:3]] == [11999, 12000] and pts[0][1] == pts[1][1] and pts[2][1] == .25, pts
    call("edit.undo")
    call("edit.undo")
    call("automation.step", track=voice["id"], at=12000, gain=.25)
    assert [p[0] for p in curve()[1:3]] == [11999, 12000]
    call("edit.undo")
    old = curve()
    call("console.curve_step", **addr, at=110400, value=.52)
    assert [p[0] for p in curve()] == [0, 110399, 110400]
    call("edit.undo")
    assert old == curve()
    call("edit.redo")
    if not call("workspace.status")["layout"]["devices"]:
        key("F6", 1)
        key("F6", 0)
    time.sleep(.6)
    input_at(206, 482, end=(206, 535))
    lane = call("workspace.status")["lanes"][voice["id"]]
    assert lane["fx_heights"][slot+":0"] == 217, lane
    key("Control_L", 1)
    input_at(807, 372)
    key("Control_L", 0)
    points = curve()
    shot("automation")
    assert len(points) == 5 and points[-1][0]-points[-2][0] == 1
    assert points[-3][1] == points[-2][1] and .75 < points[-1][1] < .8
    master = channel()["id"]
    call("workspace.select", route=master)
    input_at(26, 19)
    input_at(69, 346)
    if external:
        assert sum(e["format"].startswith("Windows ") for e in call("console.snapshot")["effects"]) == 1
        input_at(680, 382)
    input_at(969, 537, True)
    wait(lambda: not call("workspace.status")["installer_busy"], 100)
    shot("find")
    if external:
        assert json.loads(selection.read_bytes()) == initial
    else:
        assert not list(directory.glob("gpui-*.json"))
    input_at(1094, 537)
    wait(lambda: sum(e["format"].startswith("Windows ") for e in call("console.snapshot")["effects"]) == 2, 100)
    shot("activate")
    selection, = directory.glob("gpui-*.json")
    active = json.loads(selection.read_bytes())
    assert active["prefix"] == str(prefix)
    if external:
        assert initial["keys"].items() <= active["keys"].items()
    input_at(1094, 613)
    shot("scan-files")
    input_at(580, 696)
    assert json.loads(selection.read_bytes()) == active
    input_at(582, 613)
    shot("choose")
    if inline:
        def picker():
            return call("workspace.status")["plugin_picker"]

        def color(y):
            # One pixel in the fixture's result row. The hover style used
            # to hide the selected color until the pointer left the row.
            x.XGetImage.restype = c.c_void_p
            im = c.c_void_p(x.XGetImage(d, x.XDefaultRootWindow(d), 730, y, 1, 1,
                                       c.c_ulong(-1), 2))
            assert im
            rgb = x.XGetPixel(im, 0, 0)
            x.XDestroyImage(im)
            return rgb

        assert picker()["count"] == 2
        selected = color(269)
        assert selected != color(291)
        xt.XTestFakeMotionEvent(d, -1, 505, 291, 0)
        xt.XTestFakeButtonEvent(d, 1, 1, 0)
        x.XFlush(d)
        wait(lambda: color(291) == selected)
        assert picker()["index"] == 1
        xt.XTestFakeButtonEvent(d, 1, 0, 0)
        x.XFlush(d)
        time.sleep(.45)
        input_at(1101, 218)  # Clear search and filters
        has_calf = any(fx["uri"] == "http://calf.sourceforge.net/plugins/Compressor"
                       for fx in call("console.snapshot")["effects"])
        if has_calf:
            def tap(name):
                key(name, 1)
                key(name, 0)

            def choose(column, value):
                # Installed banks change the number and order of labels.
                # Traverse the real menu by keyboard, without relying on Y.
                state = picker()
                assert state["facet"]["column"] == column and not state["uris"], state
                for _ in range(state["facet"]["count"]):
                    if picker()["facet"]["value"] == value:
                        tap("Return")
                        assert picker()["facet"] is None and not picker()["uris"]
                        return
                    tap("Down")
                raise AssertionError((value, picker()))

            input_at(977, 217)  # Open maker menu
            tap("c")
            tap("a")
            assert picker()["facet"]["search"] == "ca"
            choose(1, "Calf")
            input_at(897, 218)
            tap("Right")
            assert picker()["facet"]["column"] == 1
            tap("Left")
            choose(0, "Компрессор")
            input_at(1041, 218)
            choose(2, "LV2")
            result = picker()
            assert (result["maker"], result["category"], result["format"]) == ("Calf", "Компрессор", "LV2"), result
            assert result["count"] == 1 and result["uri"].endswith("/Compressor")
            wait(lambda: any((directory.parent/"previews").glob("*.png")))
            for picture in (directory.parent/"previews").glob("*.png"):
                image = picture.read_bytes()
                assert 24 < len(image) <= 256 * 1024 and image.startswith(b"\x89PNG\r\n\x1a\n")
                assert 0 < int.from_bytes(image[16:20], "big") <= 288
                assert 0 < int.from_bytes(image[20:24], "big") <= 168
            shot("filters")
            input_at(1101, 218)
        for letter in "windows":
            key(letter, 1)
            key(letter, 0)
        assert picker()["count"] == 2
    input_at(500, 269, True)
    input_at(500, 292, True)
    input_at(1252, 830)
    wait(lambda: len(windows()) == 2, 30)
    # This fixture runs in its own PID namespace. Check the actual code mapped
    # by the engine and Wine, including when both VST formats share a group.
    mapped = set()
    images = set()
    hosts = set()
    for path in Path("/proc").glob("[0-9]*/maps"):
        try:
            for row in path.read_text(errors="replace").splitlines():
                if "dawlab-wine.exe.so" in row:
                    hosts.add(path.parent)
                if "/kit/" in row or "libardour.so" in row:
                    image = Path(row.split(maxsplit=5)[-1])
                    if image.is_file():
                        images.add(image)
                if "/kit/" in row or "yabridge" in row:
                    mapped.add(row.rsplit("/", 1)[-1])
        except (FileNotFoundError, ProcessLookupError, PermissionError):
            pass
    expected = {"dawlab-wine.exe.so", "dawlab-vst2.so", "dawlab-vst3.so"}
    assert expected <= mapped, expected - mapped
    assert len(hosts) == 2, hosts
    for image in sorted(images):
        with image.open("rb") as stream:
            print("MAPPED", image, hashlib.file_digest(stream, "sha256").hexdigest(), flush=True)
    assert not any(name.startswith(("libyabridge-", "yabridge-host")) for name in mapped)
    if inline:
        targets = [[master, fx["id"]] for fx in windows()]
        initial_right = windows()[1]["controls"][0]["value"]

        def surfaces():
            return {p["target"][1]: p for p in call("workspace.status")["plugin_host"]["editors"]}

        def both_ready():
            rows = surfaces()
            return len(rows) == 2 and all(
                (p := rows.get(target[1])) and p["target"] == target and p["windows"]
                and not p["floating"] and p["size"] and p["bounds"][2] > 20 for target in targets
            )

        call("workspace.embedded_chain", route=master, enabled=True)
        wait(both_ready, 25)
        assert call("workspace.status")["plugin_host"]["private"]
        for enabled in (False, True):
            call("workspace.panel", panel="fit_chain", enabled=enabled)
            assert call("workspace.status")["layout"]["fit_chain"] == enabled
        left, right = [surfaces()[slot]["bounds"] for _, slot in targets]
        assert left[0] + left[2] <= right[0], (left, right)
    for i, level in enumerate([.25, .5]):
        fx = windows()[i]
        assert fx["instances"] == 1 and fx["inputs"] == fx["outputs"] == 2
        if inline:
            host = surfaces()[fx["id"]]
            left, top, width, height = host["bounds"]
            if i:
                assert host["size"] == ([540, 324] if external else [360, 216])
            xfrac, yfrac = (460/600, 110/360) if i else (70/host["size"][0], 66/host["size"][1])
            input_at(round(left + width*xfrac), round(top + height*yfrac))
        else:
            input_at(202 + 334*i, 786, True)
            wait(lambda: windows()[i]["editor_open"])
            top = move_editor()
            if i:
                editor_geometry(top, (540,324) if external else (360,216))
                x.XResizeWindow(d, top, 600, 360)
                x.XFlush(d)
                time.sleep(.6)
                editor_geometry(top, (600,360))
                input_at(857 + 460, 462 + 110)
            else:
                input_at(857 + 70, 462 + 66)
        shot(f"editor{i+2}")
        wait(lambda: windows()[i]["controls"][0]["value"] == level)
        if inline:
            assert windows()[1-i]["controls"][0]["value"] == (.25 if i else initial_right)
        else:
            call("workspace.native_editor", route=master, slot=fx["id"], enabled=False)
            wait(lambda: not windows()[i]["editor_open"])
    if inline:
        first, second = [slot for _, slot in targets]

        def tap(name):
            key(name, 1)
            key(name, 0)

        def playing():
            return call("session.status")["playing"]

        def first_gain():
            return windows()[0]["controls"][0]["value"]

        def test_keys(plugin):
            assert not playing() and first_gain() == .25
            tap("space")
            if plugin:
                wait(lambda: first_gain() == .75)
                assert not playing()
                tap("a")
                wait(lambda: first_gain() == .25)
            else:
                wait(playing)
                tap("space")
                wait(lambda: not playing())
                assert first_gain() == .25
            assert not playing() and windows()[1]["controls"][0]["value"] == .5

        # Give the first Win32 child mouse focus. With capture off, its space
        # handler must never fire. Capture on must change only that instance.
        left, top, width, height = surfaces()[first]["bounds"]
        input_at(round(left + width*.48), round(top + height*.08))
        assert not surfaces()[first]["plugin_keyboard"]
        test_keys(False)
        # The button is in the pins row above the editor. It should
        # hand the next keystroke to this card without a second click.
        input_at(round(left + width) - 65, round(top) - 33)
        wait(lambda: surfaces()[first]["plugin_keyboard"])
        shot("keyboard-chain")
        test_keys(True)
        left, top, width, height = surfaces()[second]["bounds"]
        input_at(round(left + width*.48), round(top + height*.08))
        test_keys(False)
        # Enable both cards. Their HWNDs deliberately change gain by
        # different amounts for the same key. Only the focused one may react.
        call("workspace.plugin_keyboard", route=master, slot=second, enabled=True)
        assert all(p["plugin_keyboard"] for p in surfaces().values())
        tap("space")
        wait(lambda: windows()[1]["controls"][0]["value"] == 1.)
        assert first_gain() == .25 and not playing()
        tap("a")
        wait(lambda: windows()[1]["controls"][0]["value"] == .5)
        call("workspace.plugin_keyboard", route=master, slot=second, enabled=False)
        call("workspace.plugin_keyboard", route=master, slot=first, enabled=False)
        assert not any(p["plugin_keyboard"] for p in surfaces().values())
        print("PASS inline DAW/FX keyboard routing and active insert", flush=True)
        call("workspace.native_editor", route=master, slot=first, enabled=True)
        wait(lambda: surfaces()[first]["floating"] and not surfaces()[second]["floating"])
        time.sleep(1)
        move_editor(b"Probe")
        wait(lambda: 0 < surfaces()[first]["bounds"][1] < 100)
        left, top, width, height = surfaces()[first]["bounds"]

        def popup_toggle():
            input_at(857+round(left+width)-77, 475)

        input_at(857+round(left+width*.48), 462+round(top+height*.08))
        shot("keyboard-daw")
        test_keys(False)
        tap("F6")
        wait(lambda: not call("workspace.status")["layout"]["devices"])
        tap("F6")
        wait(lambda: call("workspace.status")["layout"]["devices"])
        popup_toggle()
        wait(lambda: surfaces()[first]["plugin_keyboard"])
        shot("keyboard-fx")
        test_keys(True)
        popup_toggle()
        wait(lambda: not surfaces()[first]["plugin_keyboard"])
        test_keys(False)
        print("PASS floating DAW/FX keyboard button, space, letter and F6", flush=True)
        call("workspace.embedded_chain", route=master, enabled=False)
        wait(lambda: list(surfaces()) == [first] and surfaces()[first]["floating"])
        assert windows()[0]["editor_open"] and not windows()[1]["editor_open"]
        call("workspace.embedded_editor", route=master, slot=second, enabled=True)
        call("workspace.embedded_editor", route=master, slot=first, enabled=True)
        wait(both_ready)
        call("workspace.embedded_editor", route=master, slot=first, enabled=False)
        wait(lambda: list(surfaces()) == [second] and not windows()[0]["editor_open"])
        assert windows()[1]["editor_open"]
        call("workspace.embedded_editor", route=master, slot=first, enabled=True)
        wait(both_ready, 20)
        call("workspace.embedded_chain", route=master, enabled=False)
        wait(lambda: not surfaces() and not any(s["editor_open"] for s in windows()))

        def mixer_controls():
            def inline_ports(slot):
                lane = call("workspace.status")["lanes"].get(master, {})
                return lane.get("inserts", {}).get(slot, {}).get("ports", [])

            # Pin the control from a filtered generic panel, not by an index in
            # the visible list. Its sibling and both DSP values must stay intact.
            original = [s["controls"][0]["value"] for s in windows()]
            revision = call("workspace.status")["revision"]
            for i, (_, slot) in enumerate(targets):
                port = windows()[i]["controls"][0]
                call("workspace.plugin", route=master, slot=slot, query=port["label"], enabled=True)
                time.sleep(.35)
                panel = call("workspace.status")["plugin"]
                assert panel["slot"] == slot and panel["query"] == port["label"]
                panel_x, panel_y = map(round, panel["position"])
                input_at(panel_x+18, panel_y+69)
                shot("mixer-control-"+str(i))
                wait(lambda: inline_ports(slot) == [port["index"]])
                assert not inline_ports(targets[1-i][1])
                call("workspace.history", redo=False)
                assert not inline_ports(slot)
                call("workspace.history", redo=True)
                assert inline_ports(slot) == [port["index"]]
                input_at(panel_x+18, panel_y+69)
                wait(lambda: not inline_ports(slot))
                call("workspace.plugin", route=master, slot=slot, query="", enabled=False)
            assert [s["controls"][0]["value"] for s in windows()] == original
            assert call("workspace.status")["revision"] == revision
            print("PASS per-instance mixer controls from filtered panels, view undo/redo, unchanged DSP", flush=True)

        mixer_controls()
        if has_calf:
            # The default native path on X11 should use the same GPUI title
            # bar. Remove this temporary effect before checking the reference mix.
            uri = "http://calf.sourceforge.net/plugins/Compressor"
            call("console.insert", route=master, uri=uri, post=False)
            native = next(p["id"] for p in channel()["slots"] if p.get("uri") == uri)
            call("workspace.native_editor", route=master, slot=native, enabled=True)
            wait(lambda: surfaces().get(native, {}).get("size"), 15)
            assert surfaces()[native]["floating"] and not surfaces()[native]["plugin_keyboard"]
            time.sleep(.65)
            move_editor(b"Compressor")
            test_keys(False)
            shot("keyboard-lv2")
            call("workspace.native_editor", route=master, slot=native, enabled=False)
            wait(lambda: not surfaces())
            call("edit.undo")
            assert not any(p.get("uri") == uri for p in channel()["slots"])
            print("PASS native LV2 floating editor DAW transport", flush=True)
        else:
            print("SKIP optional Calf editor (absent in source kit)")
    call("session.save")
    shot("channel")
    input_at(1664, 20)
    assert app.wait(timeout=45) == 0
    session, = out.glob("*/Studio/Studio.ardour")
    journey = bool(os.environ.get("TEST_JOURNEY"))
    app = start(session, subtitles=journey)
    connect()
    assert [s["controls"][0]["value"] for s in windows()] == [.25, .5]
    assert curve() == points
    if external:
        # The next launch should switch back to the managed prefix, which lacks
        # VST3. This session, its save verifier and its render still need VST3.
        input_at(26, 19)
        input_at(69, 346)
        input_at(617, 382)
        input_at(969, 537)
        wait(lambda: not call("workspace.status")["installer_busy"], 100)
        input_at(1094, 537)
        wait(lambda: json.loads(selection.read_bytes())["prefix"] == str(default), 70)
        time.sleep(.8)
        shot("pending")
        assert [s["controls"][0]["value"] for s in windows()] == [.25, .5]
        key("Escape", 1)
        key("Escape", 0)
        call("session.save")
    if os.environ.get("TEST_UI_FAULT"):
        import signal
        sys.path.insert(0, "/winhost")
        import faults
        if journey:
            import test_session_pass
            session, xruns = test_session_pass.record(call, channel, key, wait, out, faults)
            test_session_pass.route(call, channel)
            shot("recorded-and-routed")
            reference = Path(tempfile.mkdtemp()) / "Studio"
            shutil.copytree(session.parent, reference)
        pid = faults.targets(False)[faults.MODULES[0]]
        faults.inject(pid, signal.SIGKILL)
        wait(lambda: "Сбой Windows VST" in call("workspace.status")["notice"])
        assert "Lab Click Probe" in call("workspace.status")["notice"]
        def reported():
            counts = call("workspace.status")["plugin_host"]["audio"]
            return counts and counts["failed"] == 1 and counts["skipped"] > 0
        wait(reported)
        print("PASS GPUI DSP counters", call("workspace.status")["plugin_host"]["audio"], flush=True)
        assert windows()[0]["controls"][0]["display"] == "VST ERR"
        assert windows()[1]["controls"][0]["value"] == .5
        shot("fault")
        print("PASS GPUI warning", call("workspace.status")["notice"], flush=True)
        call("session.save")
    input_at(1664, 20)
    assert app.wait(timeout=45) == 0
    wet, dry = (verify_render(session, flag, prefix, preserve_graph=journey) for flag in [True, False])
    assert len(wet) == len(dry) == 1536000 and max(dry) > .001
    if journey:
        before = verify_render(reference / session.name, True, prefix)
        repeat = verify_render(session, True, prefix)
        for label, other, factor in [("before", before, 1.), ("repeat", repeat, 1.), ("dry", dry, .125)]:
            indexes = [i for i, (x, y) in enumerate(zip(wet, other)) if x != y * factor]
            if indexes:
                first = indexes[0]
                print("PCM comparison", label, len(indexes), "from", first, "to", indexes[-1],
                      wet[first], other[first]*factor,
                      "peak", max(abs(wet[i]-other[i]*factor) for i in indexes), flush=True)
            else:
                print("PCM exact", label, len(wet), flush=True)
        assert before == wet == repeat
    assert all(x == y*.125 for x, y in zip(wet, dry))
    if journey:
        assert not xruns, f"{xruns} XRUN(s) during the take"
    mode = "embedded editors, filters, selection" if inline else "moved and resized windows"
    print("PASS", prefix, "GPUI, step, VST2 + VST3,", mode, "save, reopen, exact PCM", len(wet))


if __name__ == "__main__":
    private() if sys.argv[1:] == ["--private"] else run_fixture()
