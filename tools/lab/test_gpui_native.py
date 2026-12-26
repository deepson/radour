# SPDX-License-Identifier: GPL-3.0-or-later
"""Exercise the GPUI example against the synthetic test_dummy.py fixture in private Xvfb."""
import argparse
from contextlib import nullcontext
import ctypes as c
import math
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import time
import xml.etree.ElementTree as ET


def check_gain(file, expected):
    root = ET.parse(file)
    control = 'Processor[@type="amp"]/Controllable[@name="gaincontrol"]'
    for name, gain in [("Анна А", expected), ("Master", 1.0)]:
        element = root.find(f'Routes/Route[@name="{name}"]/{control}')
        assert element is not None
        assert math.isclose(float(element.get("value")), gain, abs_tol=1e-8)


def run(args):
    target = (nullcontext(tempfile.mkdtemp(dir=args.keep, prefix="native-ui-"))
              if args.keep else tempfile.TemporaryDirectory(prefix="native-ui-"))
    with target as name:
        tmp = Path(name).resolve(strict=True)
        print(f"Fixture {tmp}", flush=True)
        (tmp/"home").mkdir(mode=0o700)
        (tmp/"runtime").mkdir(mode=0o700)
        (tmp/"copies").mkdir(mode=0o700)
        source = args.fixture.resolve(strict=True)/"Base"
        studio = args.tree.resolve(strict=True)
        check_gain(source/"Base.ardour", 1.0)
        original = (source/"Base.ardour").read_bytes()
        if args.host.name != "dawlab-engine":
            raise ValueError("Expected the lab host named dawlab-engine")
        env = {"HOME":"/test/home", "LANG":"C.UTF-8", "LC_ALL":"C.UTF-8",
               "PATH":"/xbin:/usr/bin", "XDG_RUNTIME_DIR":"/test/runtime",
               "XDG_SESSION_TYPE":"x11", "WGPU_BACKEND":"vulkan"}
        cmd = ["bwrap", "--die-with-parent", "--unshare-net", "--unshare-pid", "--clearenv",
               "--ro-bind", "/usr", "/usr", "--ro-bind", "/etc", "/etc",
               "--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp", "--tmpfs", "/run",
               "--bind", tmp, "/test", "--chdir", "/test", "--ro-bind", source, "/test/Base",
               "--ro-bind", args.client.resolve(strict=True), "/client",
               "--ro-bind", args.host.resolve(strict=True).parent, "/host",
               "--ro-bind", Path(__file__).resolve(), "/check.py"]
        for path in [Path("/bin"),Path("/lib"),Path("/lib64"),studio/"build",studio/"share"]:
            if path.exists():
                cmd += ["--ro-bind", path, path]
        for name in ("Xvfb", "xvfb-run"):
            path = shutil.which(name)
            if not path:
                raise RuntimeError(f"Missing {name} in PATH")
            cmd += ["--ro-bind", path, "/xbin/"+name]
        if args.lavapipe:
            cmd += ["--ro-bind", args.lavapipe.resolve(strict=True), "/mesa"]
            env.update(LD_LIBRARY_PATH="/mesa/usr/lib", VK_DRIVER_FILES="/mesa/usr/share/vulkan/icd.d/lvp_icd.json")
        for key, value in env.items():
            cmd += ["--setenv", key, value]
        cmd += ["xvfb-run", "-a", "-n", "271", "-s", "-screen 0 1080x628x24 -nolisten tcp",
                "dbus-run-session", "--", "python3", "-B", "/check.py", "--inside"]
        with (tmp/"isolation.log").open("wb") as log:
            subprocess.run(cmd, check=True, stderr=log, timeout=70)
        assert (source/"Base.ardour").read_bytes()==original
        saved, = (tmp/"copies").glob("*/Base/Base.ardour")
        assert saved.parent.parent.stat().st_mode & 0o077 == 0
        check_gain(saved, 10**(-1/20))
        print("PASS GPUI, seek, play/stop, undo/redo, save -1 dB, discard -2 dB, unchanged master and source")


def inside():
    if (str(Path(__file__))!="/check.py" or os.getenv("HOME")!="/test/home" or
            not os.getenv("DISPLAY","").startswith(":") or Path.cwd()!=Path("/test")):
        raise RuntimeError("Requires the disposable bwrap/Xvfb environment")
    x = c.CDLL("libX11.so.6")
    xt = c.CDLL("libXtst.so.6")
    x.XOpenDisplay.restype = c.c_void_p
    d = c.c_void_p(x.XOpenDisplay(None))
    assert d
    root = x.XDefaultRootWindow(d)
    x.XGetImage.restype = c.c_void_p
    x.XGetPixel.restype = c.c_ulong

    def pixel(x0, y0):
        image = c.c_void_p(x.XGetImage(d, root, x0, y0, 1, 1, c.c_ulong(-1), 2))
        assert image
        try:
            return x.XGetPixel(image, 0, 0) & 0xFFFFFF
        finally:
            x.XDestroyImage(image)

    def wait(test, seconds=5):
        deadline = time.monotonic() + seconds
        while not test():
            assert proc.poll() is None and time.monotonic() < deadline
            time.sleep(.04)

    def key(name):
        code = x.XKeysymToKeycode(d,x.XStringToKeysym(name.encode()))
        for state in (1,0):
            xt.XTestFakeKeyEvent(d,code,state,0)
            x.XFlush(d)
            time.sleep(.06)

    def click(x0,y0):
        xt.XTestFakeMotionEvent(d,-1,x0,y0,0)
        x.XFlush(d)
        time.sleep(.1)
        for down in (1,0):
            xt.XTestFakeButtonEvent(d,1,down,0)
            x.XFlush(d)
            time.sleep(.06)
        time.sleep(.3)

    def shot(name):
        subprocess.run(["magick","import","-window","root",name+".png"], check=True, timeout=8)

    with open("gui.log","wb") as log:
        proc = subprocess.Popen(["/client","/host/dawlab-engine","/test/Base/Base.ardour","/test/copies"], stdout=log, stderr=log)
        try:
            wait(lambda: pixel(40,400)==0x444649, 15)
            shot("open")
            click(105,405)
            wait(lambda: pixel(11,170)==0xd9a79a, 18)
            shot("session")
            key("Right")
            wait(lambda: pixel(540,105)==0x9bdd91)
            key("Home")
            wait(lambda: pixel(540,105)==0x151618)
            key("space")
            wait(lambda: pixel(380,105)==0x9bdd91, 2)
            shot("rolling")
            key("space")
            wait(lambda: pixel(930,175)==0x444649)
            click(941,185)
            shot("edit")
            wait(lambda: pixel(939,58)==0x444649)
            click(806,71)
            wait(lambda: pixel(858,58)==0x444649)
            click(880,71)
            click(981,70)
            shot("saved")
            saved, = Path("copies").glob("*/Base/Base.ardour")
            check_gain(saved, 10**(-1/20))
            before = saved.read_bytes()
            click(941,185)
            click(1057,25)
            wait(lambda: pixel(321,541)==0x482e29)
            shot("confirm")
            assert proc.poll() is None
            click(981,543)
            assert proc.wait(timeout=12)==0
            assert saved.read_bytes()==before
        except BaseException:
            shot("failure")
            print(Path("gui.log").read_text(errors="replace")[-2000:])
            raise
        finally:
            if proc.poll() is None:
                proc.terminate()
                proc.wait(timeout=5)
            x.XCloseDisplay(d)


if __name__=="__main__":
    if not __debug__:
        raise SystemExit("Run without -O to keep test assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tree", type=Path, default=Path(__file__).resolve().parents[2] if __file__!="/check.py" else Path("/"))
    parser.add_argument("--client", type=Path)
    parser.add_argument("--host", type=Path)
    parser.add_argument("--fixture", type=Path)
    parser.add_argument("--keep", type=Path)
    parser.add_argument("--lavapipe", type=Path)
    parser.add_argument("--inside", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.inside:
        inside()
    elif not all((args.client, args.host, args.fixture)):
        parser.error("--client, --host and --fixture required")
    else:
        run(args)
