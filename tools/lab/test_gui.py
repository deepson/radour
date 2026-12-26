#!/usr/bin/env python3
"""Exercise only a private Xvfb server, clean HOME and the Dummy backend on Linux."""
# SPDX-License-Identifier: GPL-3.0-or-later
import argparse
import ctypes as c
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time
import xml.etree.ElementTree as ET


def run_isolated(studio, tmp, scenario=None, *, timeout=60, music=None):
    """Run a GUI scenario with a generated demo, private X server and no network."""
    # The demo is generated from source, never copied from a user's session.
    here = Path(__file__).resolve().parent
    if music:
        child = shutil.copytree(music/"examples/Music", tmp/"Music")
        (child/".dawlab-copy-v1").write_text("Music.ardour\n")
    else:
        child = tmp / "Studio"
        subprocess.run([sys.executable, "-B", here/"make_demo.py", "--bin", studio/"bin", child], check=True)
    state = ET.parse(child/"instant.xml")
    ET.SubElement(state.getroot(), "Main", {"x":"0", "y":"0", "w":"1920", "h":"1080", "current-tab":"editor"})
    if music:
        ET.SubElement(state.getroot(), "Editor", {"zoom":"120", "playhead":"24000", "left-frame":"0"})
    else:
        state.find("Editor").attrib.update({"zoom":"105", "lab-smooth-follow":"1", "follow-playhead":"1"})
        state.find("DAWLabMonitor").set("video", "/test/Studio/Studio.mkv")
    state.write(child/"instant.xml", encoding="utf-8")
    config = tmp/"home/.config/dawlab9"
    config.mkdir(parents=True)
    (config/".a9").touch()
    (config/".nevernag").touch()
    (config/"instant.xml").write_text('<instant><no-memory-warning/><Main x="0" y="0" w="1920" h="1080" current-tab="editor"/></instant>')
    (config/"config").write_text("""<Ardour>
<Config><Option name="hide-dummy-backend" value="0"/></Config>
<Extra><AudioMIDISetup><EngineStates>
<State backend="None (Dummy)" driver="Normal Speed" device="Silence" input-device="" output-device="" sample-rate="48000" buffer-size="1024" n-periods="0" input-latency="0" output-latency="0" lm-input="" lm-output="" active="1" use-buffered-io="0" midi-option="1 in, 1 out, Silence" lru="1"><MIDIDevices/></State>
</EngineStates></AudioMIDISetup></Extra></Ardour>""")
    (tmp/"runtime").mkdir(mode=0o700)
    backend = studio/"lib/ardour9/backends"
    (tmp/"only-dummy").mkdir()
    shutil.copy(backend/"libdummy_audiobackend.so", tmp/"only-dummy")
    env = {"HOME":"/test/home", "LANG":"ru_RU.UTF-8", "LC_ALL":"ru_RU.UTF-8",
           "XDG_RUNTIME_DIR":"/test/runtime", "PATH":"/xbin:/usr/bin", "GDK_BACKEND":"x11",
           "ARDOUR_BACKEND_PATH":"/test/only-dummy", "XDG_SESSION_TYPE":"x11"}
    cmd = ["bwrap","--die-with-parent","--unshare-net","--unshare-pid","--clearenv",
           "--ro-bind","/usr","/usr","--ro-bind","/etc","/etc","--proc","/proc","--dev","/dev",
           "--tmpfs","/tmp","--tmpfs","/run","--bind",tmp,"/test","--chdir","/test",
           "--ro-bind",studio,studio,"--ro-bind",tmp/"only-dummy",backend,
           "--ro-bind",here/"test_gui.py","/check.py"]
    if music:
        cmd += ["--ro-bind", here.parents[1]/"run.sh", "/workspace/run.sh",
                "--ro-bind", music/"host/lv2", "/workspace/local/GPUI/host/lv2",
                "--setenv", "PREFIX", studio, "--setenv", "LV2_PATH", "/test/empty"]
    if scenario is not None:
        cmd += ["--ro-bind", scenario, "/scenario.py"]
    for folder in ("/bin","/lib","/lib64"):
        if Path(folder).exists():
            cmd += ["--ro-bind",folder,folder]
    for binary in ("xvfb-run","Xvfb"):
        src = shutil.which(binary)
        if not src:
            raise RuntimeError(f"Missing {binary} in PATH")
        cmd += ["--ro-bind",src,"/xbin/"+binary]
    for key,value in env.items():
        cmd += ["--setenv",key,value]
    cmd += ["xvfb-run","-a","-n","225","-s","-screen 0 1920x1080x24 -nolisten tcp","dbus-run-session",
            "--","python3","/check.py","--inside",studio]
    subprocess.run(cmd, check=True, timeout=timeout)
    return child, config


def test(studio, tmp, music=None):
    child, config = run_isolated(studio, tmp, music=music)
    if music:
        xml = ET.parse(child/"Music.ardour")
        assert xml.find('Routes/Route/Processor[@unique-id="urn:dawlab:octet"]') is not None
        assert len(xml.findall('Playlists/Playlist/Region')) == 16
        from test_pcm import payload, run
        reference = shutil.copytree(music/"examples/Music", tmp/"original/Music")
        run(tmp/"profile", "/usr/bin/ardour9-export", "-s", "48000", "-b", "float",
            "-o", tmp/"stock.wav", reference, "Music",
            lv2=str(music/"host/lv2") + ":/usr/lib/ardour9/LV2")
        subprocess.run([sys.executable, "-B", Path(__file__).parent/"music/render.py",
                        music/"host", studio, child/"Music.ardour", tmp/"after.wav"],
                       check=True, timeout=90)
        data = payload(tmp/"after.wav", "float", 768000)
        assert any(data) and data == payload(tmp/"stock.wav", "float", 768000)
        print("PASS  --music-editor, Octet LV2, transport, 16 regions, save, reopen and exact PCM")
        return
    # Check persisted state after a real GUI shutdown.
    editor = ET.parse(child/"instant.xml").find("Editor")
    assert editor.get("lab-smooth-follow")=="1"
    assert int(editor.get("left-frame")) > 0
    assert int(editor.get("playhead")) == 340800, editor.get("playhead")
    span = editor.find("Selection/TimelineRange")
    ticks = int(ET.parse(child/"Studio.ardour").find("TempoMap").get("superclocks-per-second"))
    assert span is not None, ET.tostring(editor.find("Selection"))
    assert span.get("start") == f"a{91*ticks//10}" and span.get("end")==f"a{118*ticks//10}", span.attrib
    print("PASS  Ника · locate 7.1 s · range 9.1–11.8 s")
    assert (config/"config").is_file()
    print("PASS  GUI launch, follow, closure, session preferences")


def inside(studio):
    if (str(Path(__file__))!="/check.py" or os.getenv("HOME")!="/test/home" or
            not os.getenv("DISPLAY","").startswith(":") or Path.cwd()!=Path("/test")):
        raise RuntimeError("Requires the disposable bwrap/Xvfb environment")
    x = c.CDLL("libX11.so.6")
    xt = c.CDLL("libXtst.so.6")
    x.XOpenDisplay.restype = c.c_void_p
    d = c.c_void_p(x.XOpenDisplay(None))
    assert d
    root = x.XDefaultRootWindow(d)
    class XImage(c.Structure):
        _fields_ = [(k,c.c_int) for k in ("width","height","offset","format")] + [("data",c.c_void_p)]
    x.XGetImage.restype = c.POINTER(XImage)

    def cursor():
        img = x.XGetImage(d,root,305,140,1610,1,c.c_ulong(-1),2)
        assert img
        try:
            row = c.string_at(img.contents.data,1610*4)
            red = row.find(bytes((0,0,241)))
            if red < 0:
                red = row.find(bytes((0,0,241,255)))
            return 305+red//4 if red>=0 else None
        finally:
            x.XDestroyImage(img)

    def key(names):
        codes = [x.XKeysymToKeycode(d,x.XStringToKeysym(k.encode())) for k in names.split("+")]
        for state,order in ((1,codes),(0,reversed(codes))):
            for code in order:
                xt.XTestFakeKeyEvent(d,code,state,0)
                x.XFlush(d)
                time.sleep(.04)

    scenario = None
    if Path("/scenario.py").is_file():
        import scenario
        scenario.prepare()
    with open("gui.log","wb") as log:
        music = Path("/workspace/run.sh").is_file()
        launcher = ["/workspace/run.sh", "--music-editor"] if music else [studio/"start.sh"]
        session = "/test/Music/Music.ardour" if music else "/test/Studio/Studio.ardour"
        proc = subprocess.Popen([*launcher,"-a","-n","-P","-c","isolated-frontend",
                                 session], stdout=log,stderr=log)
        try:
            for _ in range(getattr(scenario, "STARTUP_POLLS", 120)):
                time.sleep(.12)
                xt.XTestFakeMotionEvent(d,-1,1355,678,0)
                x.XFlush(d)
                if cursor() is not None or proc.poll() is not None:
                    break
            assert cursor() is not None, "Playhead not visible"
            time.sleep(.5)
            if music:
                assert "/octet.lv2/octet.so" in Path(f"/proc/{proc.pid}/maps").read_text()
                before = Path(session).stat().st_mtime_ns
                key("space")
                positions = set()
                for _ in range(24):
                    time.sleep(.025)
                    positions.add(cursor())
                key("space")
                assert len(positions - {None}) >= 4, positions
                key("Control_L+s")
                time.sleep(.5)
                key("Control_L+q")
                assert proc.wait(timeout=12) == 0
                assert Path(session).stat().st_mtime_ns > before
                return
            if scenario:
                scenario.exercise(proc, x, xt, d, key)
                return
            key("space")
            positions = []
            start = time.monotonic()
            while time.monotonic()-start < 4.3:
                pos = cursor()
                if pos is not None and (not positions or positions[-1] != pos):
                    positions.append(pos)
                time.sleep(.012)
            key("space")
            drops = [a-b for a,b in zip(positions,positions[1:]) if b<a]
            print("Observed cursor positions",len(positions),"page turn (px)",drops)
            assert len(positions) > 15 and len(drops) >= 3 and sum(drops)>600 and max(drops)<900, positions
            # At 4.3 s project navigation would find Ян at 7 s. On Ника the
            # next line is at 9.1 s, with a two-second pre-roll.
            xt.XTestFakeMotionEvent(d,-1,193,371,0)
            for down in (1,0):
                xt.XTestFakeButtonEvent(d,1,down,0)
                x.XFlush(d)
                time.sleep(.1)
            xt.XTestFakeMotionEvent(d,-1,1355,678,0)
            x.XFlush(d)
            key("Alt_L+Page_Down")
            time.sleep(.5)
            key("Alt_L+Home")
            time.sleep(.4)
            key("Control_L+q")
            assert proc.wait(timeout=12)==0
        except BaseException:
            subprocess.run(["magick","import","-window","root","failure.png"],check=False)
            print(Path("gui.log").read_text(errors="replace")[-1700:],file=sys.stderr)
            raise
        finally:
            if proc.poll() is None:
                proc.terminate()
                proc.wait(timeout=6)
            x.XCloseDisplay(d)


if __name__=="__main__":
    root = Path(__file__).resolve().parents[2] if __file__!="/check.py" else Path("/")
    default = root/"local/Studio" if (root/"local/Studio/start.sh").exists() else root.parent/"Studio"
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--inside",action="store_true",help=argparse.SUPPRESS)
    parser.add_argument("--music", type=Path, help="GPUI bundle with the synthetic Music template and Octet")
    parser.add_argument("--keep",type=Path,help="New directory for an isolated test session and log")
    parser.add_argument("studio",type=Path,default=default,nargs="?")
    args=parser.parse_args()
    if args.inside:
        inside(args.studio)
    elif args.keep:
        args.keep.mkdir(mode=0o700)
        test(args.studio.resolve(),args.keep.resolve(),args.music and args.music.resolve())
    else:
        with tempfile.TemporaryDirectory() as folder:
            test(args.studio.resolve(),Path(folder),args.music and args.music.resolve())
