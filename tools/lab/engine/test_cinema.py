# SPDX-License-Identifier: GPL-3.0-or-later
"""UX-01/02/03/06/09. Production GPUI, synthetic media, private X and JACK."""
import argparse
import ctypes as c
import json
import os
from pathlib import Path
import shutil
import subprocess as sp
import sys
import tempfile
import time

HERE = Path(__file__).resolve().parent
KIT = "DAW-Lab-Linux-67"


def run_fixture():
    from test_overdub import CONFIG
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--gpui", type=Path, required=True)
    parser.add_argument("--xbin", type=Path, help="Directory with Xvfb (default: bundled host or system PATH)")
    parser.add_argument("--screens", type=Path)
    parser.add_argument("--documentation", action="store_true", help="English editor and synthetic titles for the handbook")
    parser.add_argument("--engine-root", type=Path, help="Checkout with configured libardour and its share tree")
    opt = parser.parse_args()
    client = opt.gpui.resolve()
    root = (opt.engine_root or HERE.parents[2]).resolve()
    with tempfile.TemporaryDirectory() as tmp:
        folder = Path(tmp)
        (folder/"runtime").mkdir(0o700)
        config = folder/"home/.config/pipewire/pipewire.conf.d"
        config.mkdir(parents=True)
        (config/"test.conf").write_text(CONFIG.replace("QUANTUM", "1024" if opt.documentation else "512"))
        examples = client / "examples"
        if opt.documentation:
            examples = folder / "examples"
            shutil.copytree(client / "examples", examples)
            names = {"Ника":"Nika", "Ян":"Ian", "Комната":"Room", "Акценты":"Hits", "Этюд":"Etude",
                     "Сцена":"Scene", "Дубль":"Take", "Финал":"End", "Анна":"Anna",
                     "Мы готовы?":"Are we ready?", "Ещё секунду!":"One moment!",
                     "Три, два, один…":"Three, two, one…", "Мотор!":"Action!",
                     "Первая сцена.":"First scene.", "Первый дубль.":"First take.", "Снято.":"Cut."}
            for path in [examples/"Studio/Studio.ardour", examples/"Studio.ass"]:
                text = path.read_text(encoding="utf-8")
                for name, title in names.items():
                    text = text.replace(name, title)
                path.write_text(text, encoding="utf-8")
        cmd = ["bwrap", "--die-with-parent", "--unshare-net", "--unshare-pid", "--clearenv",
               "--dev", "/dev", "--proc", "/proc", "--tmpfs", "/tmp", "--tmpfs", "/run"]
        for path in ["/usr", "/etc", "/bin", "/lib", "/lib64", root/"build", root/"share"]:
            cmd.extend(["--ro-bind", path, path])
        # A fresh source build provides ACE and Octet without the optional plugin pack.
        cmd.extend(["--ro-bind-try", client.parent/KIT, "/kit/"+KIT])
        for path, target in [(HERE, "/engine"),
                             ((opt.xbin or client/"host").resolve(), "/xbin"), (examples, "/examples"),
                             (client/"host", "/kit/GPUI/host"), (client/"bin", "/kit/GPUI/bin")]:
            cmd.extend(["--ro-bind", path, target])
        cmd.extend(["--bind", folder, "/test", "--setenv", "HOME", "/test/home",
                    "--setenv", "XDG_DATA_HOME", "/test/home/.local/share",
                    "--setenv", "XDG_RUNTIME_DIR", "/test/runtime", "--setenv", "LC_ALL", "C.UTF-8",
                    "--setenv", "PATH", "/xbin:/usr/bin:/bin", "--setenv", "USER", "tester",
                    "--setenv", "RADOUR_LANGUAGE", "en" if opt.documentation else "ru",
                    "--setenv", "DISPLAY", ":77", "--chdir", "/test", "--",
                    "dbus-run-session", "bash", "-ec",
                    # The private mount and network namespaces also isolate the X sockets.
                    "Xvfb :77 -screen 0 1680x945x24 -nolisten tcp >xserver.log 2>&1 & "
                    "pipewire >pw.log 2>&1 & sleep .5; wireplumber >>pw.log 2>&1 & sleep .7; "
                    "exec python3 -Bu /engine/test_cinema.py --private"])
        try:
            sp.run(cmd, check=True, timeout=180)
        finally:
            if opt.screens:
                opt.screens.mkdir(parents=True, exist_ok=True)
                for image in folder.glob("*.png"):
                    shutil.copyfile(image, opt.screens/image.name)


def private():
    if (HERE != Path("/engine") or Path.cwd() != Path("/test") or Path("/dev/snd").exists()
            or os.environ["HOME"] != "/test/home" or not os.environ["DISPLAY"].startswith(":")):
        raise RuntimeError("Private Xvfb fixture only")
    x = c.CDLL("libX11.so.6")
    xt = c.CDLL("libXtst.so.6")
    x.XOpenDisplay.restype = c.c_void_p
    d = c.c_void_p(x.XOpenDisplay(None))
    assert d

    def resize(width, height):
        children = c.POINTER(c.c_ulong)()
        count, root, parent = c.c_uint(), c.c_ulong(), c.c_ulong()
        assert x.XQueryTree(d, x.XDefaultRootWindow(d), c.byref(root), c.byref(parent),
                            c.byref(children), c.byref(count))
        try:
            for i in range(count.value):
                name = c.c_char_p()
                if not x.XFetchName(d, children[i], c.byref(name)):
                    continue
                client = name.value.startswith(b"Radour ")
                x.XFree(name)
                if client:
                    x.XResizeWindow(d, children[i], width, height)
                    x.XFlush(d)
                    time.sleep(.5)
                    return
            raise AssertionError("Missing Radour main window")
        finally:
            x.XFree(children)

    def input_at(x0, y0, button=1):
        xt.XTestFakeMotionEvent(d, -1, x0, y0, 0)
        x.XFlush(d)
        time.sleep(.12)
        for down in [1, 0]:
            xt.XTestFakeButtonEvent(d, button, down, 0)
            x.XFlush(d)
            time.sleep(.06)
        time.sleep(.27)

    def drag_title(x0, y0, dx, dy):
        xt.XTestFakeMotionEvent(d, -1, x0, y0, 0)
        x.XFlush(d)
        time.sleep(.28)
        xt.XTestFakeButtonEvent(d, 1, 1, 0)
        x.XFlush(d)
        time.sleep(.17)
        for i in range(1, 6):
            xt.XTestFakeMotionEvent(d, -1, x0+dx*i//5, y0+dy*i//5, 0)
            x.XFlush(d)
            time.sleep(.07)
        xt.XTestFakeButtonEvent(d, 1, 0, 0)
        x.XFlush(d)
        time.sleep(.30)

    def key(name, down):
        code = x.XKeysymToKeycode(d, x.XStringToKeysym(name.encode()))
        xt.XTestFakeKeyEvent(d, code, down, 0)
        x.XFlush(d)
        time.sleep(.16)

    def shot(name):
        xt.XTestFakeMotionEvent(d, -1, 770, 17, 0)
        x.XFlush(d)
        time.sleep(.35)
        sp.run(["magick", "import", "-window", "root", name+".png"], check=True)

    def wait(check, timeout=8):
        limit = time.monotonic()+timeout
        while not check():
            if time.monotonic() > limit:
                shot("failure")
                raise TimeoutError(check)
            time.sleep(.35)

    out = Path("/test/exports")
    out.mkdir()

    def start(session):
        return sp.Popen(["/kit/GPUI/bin/daw-lab", "--samples", "/examples", "--out", out,
                         "--ardour", session, "--live", "--mcp", "--video", "/examples/Studio.mkv", "--subs", "/examples/Studio.ass"],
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

    def connect():
        rpc("initialize", dict(protocolVersion="2025-11-25", capabilities={}, clientInfo=dict(name="live", version="1")))
        rpc("notifications/initialized", {}, True)
        time.sleep(2)

    connect()

    def status():
        return call("workspace.status")

    def layout():
        return status()["layout"]

    def esc():
        key("Escape", 1)
        key("Escape", 0)

    english = os.environ["RADOUR_LANGUAGE"] == "en"
    assert status()["ui_language"] == ("en" if english else "ru")
    initial = layout()
    assert initial['theme'] == 'cinema' and initial['devices']
    assert {k for k, on in initial['tabs'].items() if on} == {'editor', 'mixer'}
    call('workspace.select', route=channel('Nika' if english else 'Ника')['id'])
    wait(lambda: status()['video_ready'] and status()['thumbnails'] > 0)
    call('transport.seek', frame=122400)
    time.sleep(0.8)
    shot('cinema')
    input_at(128, 22)
    shot('menu')
    input_at(152, 372)
    assert status()['preferences'] == 0
    # Fixed 816 x 540 panel, 1680 x 945 viewport. The same nav coordinates
    # must work after every tab, including the keyboard editor and language list.
    for tab in range(10):
        input_at(485, 256 + tab * 32)
        assert status()['preferences'] == tab, (tab, status()['preferences'])
        if english:
            shot('settings-' + str(tab))
    input_at(1227, 220)
    assert status()['preferences'] is None
    print('PASS ten stable tabs and close target')
    for mouse, midi in [(1, False), (3, True)]:
        input_at(1273 if english else 1232, 22, mouse)
        assert status()['connections']['midi'] == midi
        if english and not midi:
            shot('patchbay')
        esc()
    input_at(1305 if english else 1264, 22)
    assert status()['plugin_manager'] is not None
    esc()
    print('PASS menu, preferences, audio and MIDI patchbay, plugin manager')
    input_at(295, 704)
    assert layout()['page'] == 'split' and (not layout()['devices'])
    shot('dock')
    input_at(230, 625)
    assert layout()['page'] == 'editor' and layout()['devices']
    input_at(1277, 704)
    assert not layout()['devices']
    input_at(1590, 68)
    assert layout()['devices']

    for px, k in [(1526, 'strip'), (1448, 'ruler'), (1480, 'dialogue'), (1622, 'video')]:

        def current():
            return layout()['timing'][k] if k == 'dialogue' else layout()[k]
        old = current()
        input_at(px, 69)
        assert current() != old, k
        input_at(px, 69)
        assert current() == old, k
    input_at(1524, 20)
    assert layout()['page'] == 'mixer'
    shot('mixer')
    input_at(1440, 23)
    assert layout()['page'] == 'editor'
    print('PASS dock, editor, mixer, strip, filmstrip, subtitles and monitor')
    # Same automation and camera across all four palettes.
    voice = channel('Nika' if english else 'Ника')
    slot = next((p['id'] for p in voice['slots'] if p['kind'] == 'fader'))
    target = dict(route=voice['id'], slot=slot, index=0)
    call('workspace.fx_lane', **target, enabled=True)
    call('workspace.fx_height', **target, height=76)
    call('console.curve_draw', **target, times=[110400, 168000, 225600, 300000, 455200, 595200, 700800], values=[0.68, 0.68, 0.48, 0.54, 0.69, 0.65, 0.71])
    call('workspace.panel', panel='ruler', enabled=False)
    call('workspace.panel', panel='video', enabled=False)
    call('workspace.panel', panel='master', enabled=False)
    for theme in ['cinema', 'graphite', 'studio', 'focus']:
        call('workspace.theme', theme=theme)
        assert layout()['theme'] == theme
        shot('theme-' + theme)
    call('workspace.history', redo=False)
    assert layout()['theme'] == 'studio'
    call('workspace.history', redo=True)
    assert layout()['theme'] == 'focus'
    call('workspace.panel', panel='video', enabled=True)
    call('workspace.panel', panel='ruler', enabled=True)
    input_at(1241 if english else 1199, 22, 3)
    assert status()['preferences'] == 8
    input_at(768, 306)
    assert layout()['theme'] == 'cinema'
    input_at(640, 443)
    assert layout()['tabs']['recorder']
    shot('prefs')
    esc()
    key('F10', 1)
    key('F10', 0)
    assert layout()['page'] == 'cues'
    key('F3', 1)
    key('F3', 0)
    assert layout()['page'] == 'editor'
    for tab in ['editor', 'mixer', 'recorder', 'cues', 'piano']:
        call('workspace.panel', panel='tab_' + tab, enabled=True)
    shot('tabs')
    if english:
        key('F8', 1)
        key('F8', 0)
        if layout()['page'] == 'piano':
            shot('piano')
        key('F3', 1)
        key('F3', 0)
    resize(960, 620)
    shot('compact')
    input_at(126, 23)
    input_at(150, 373)
    assert status()['preferences'] == 0
    esc()
    resize(1680, 945)
    for theme in ['cinema', 'studio']:
        call('workspace.theme', theme=theme)
        for dialog in ['new_session', 'open_session', 'recent', 'snapshot', 'preferences', 'session_settings',
                       'add_tracks', 'import', 'export', 'windows_vst']:
            assert call('workspace.dialog', name=dialog, visible=True)['dialog'] == dialog
            shot(theme+'-'+dialog)
            if dialog == 'add_tracks':
                drag_title(630, 306, 110, 75)
                shot(theme+'-moved')
                # The close button must move with the form. It must not create a track.
                input_at(1157+110, 306+75)
                assert status()['new_channels'] is None
            elif dialog == 'preferences':
                drag_title(650, 220, -150, -90)
                shot(theme+'-prefs-moved')
                input_at(1227-150, 220-90)
                assert status()['preferences'] is None
            elif dialog == 'new_session':
                # Reject an unrelated request rather than replacing an unsaved form.
                result = rpc('tools/call', dict(name='workspace.dialog', arguments=dict(name='add_tracks', visible=True)))
                assert result['isError'] and status()['dialog'] == dialog
                esc()
                assert status()['dialog'] is None
            else:
                assert call('workspace.dialog', name=dialog, visible=False)['dialog'] is None
        call('workspace.plugin_manager', enabled=True, query="", filter="all")
        shot(theme+'-manager')
        esc()
        for name in ['clock','locations','transport']:
            call('workspace.window', name=name, visible=True)
            wait(lambda: status()['windows'][name]['visible'])
            shot(theme+'-'+name)
            call('workspace.window', name=name, visible=False)
            wait(lambda: not status()['windows'][name]['visible'])
    print('PASS ten dialogs, title drag, close, Escape, conflicting requests and floating tool windows in dark and light')
    call('session.save')
    call('workspace.theme', theme='graphite')
    input_at(1657, 22)
    assert app.wait(timeout=20) == 0
    app = start('/examples/Studio/Studio.ardour')
    connect()
    assert layout()['theme'] == 'graphite'
    assert all((layout()['tabs'][k] for k in ['editor', 'mixer', 'recorder', 'cues', 'piano']))
    shot('restored')
    input_at(1657, 22)
    assert app.wait(timeout=20) == 0
    print('PASS four palettes, undo, redo, hidden F10 page, custom tabs and profile restart')


if __name__ == "__main__":
    private() if sys.argv[1:] == ["--private"] else run_fixture()
