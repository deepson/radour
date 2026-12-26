#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Exercise pre-session input and save/quit on private Xvfb with Dummy.

The original SIGFPE depends on GTK dispatch order. Passing this smoke test
alone does not prove that a motion arrived in the pre-session interval.
"""
import argparse
import ctypes as c
import os
from pathlib import Path
import resource
import shutil
import signal
import subprocess
import tempfile
import time
import xml.etree.ElementTree as ET


def isolated(studio, tmp, mode):
    tmp = tmp.resolve()
    for part in ("home", "runtime", "only-dummy"):
        (tmp/part).mkdir(mode=0o700)
    lib = Path("/studio/lib/ardour9")
    shutil.copy(studio/"lib/ardour9/backends/libdummy_audiobackend.so", tmp/"only-dummy")
    cmd = ["bwrap", "--die-with-parent", "--unshare-net", "--unshare-pid", "--unshare-ipc",
           "--clearenv", "--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp", "--tmpfs", "/run",
           "--bind", tmp, "/test", "--chdir", "/test"]
    for entry in ("/usr", "/etc", "/bin", "/lib", "/lib64"):
        if Path(entry).exists():
            cmd += ["--ro-bind", entry, entry]
    for base in (Path("/usr/lib"), Path("/usr/local/lib")):
        for directory in ("lv2", "vst", "vst3", "lxvst", "linux_vst", "clap", "ladspa"):
            if (base/directory).is_dir():
                cmd += ["--tmpfs", base/directory]
    for part in ("etc", "lib", "share", "start.sh"):
        cmd += ["--ro-bind", studio/part, Path("/studio")/part]
    cmd += ["--ro-bind", tmp/"only-dummy", lib/"backends", "--ro-bind", Path(__file__).resolve(), "/motion.py"]
    for name in ("Xvfb", "xvfb-run"):
        src = shutil.which(name)
        if not src:
            raise RuntimeError(f"Missing {name} in PATH")
        cmd += ["--ro-bind", src, "/xbin/"+name]
    env = dict(HOME="/test/home", LANG="ru_RU.UTF-8", LC_ALL="ru_RU.UTF-8", XDG_RUNTIME_DIR="/test/runtime",
               PATH="/xbin:/usr/bin", GDK_BACKEND="x11", ARDOUR_BACKEND_PATH=str(lib/"backends"),
               XDG_SESSION_TYPE="x11", LV2_PATH=str(lib/"LV2"))
    for name, value in env.items():
        cmd += ["--setenv", name, value]
    cmd += ["xvfb-run", "-a", "-n", "235", "-s", "-screen 0 1920x1080x24 -nolisten tcp",
            "dbus-run-session", "--", "python3", "-B", "/motion.py", "--inside", mode]
    subprocess.run(cmd, check=True, timeout=70)


def inside(mode):
    if (str(Path(__file__)) != "/motion.py" or os.getenv("HOME") != "/test/home" or
            not os.getenv("DISPLAY", "").startswith(":") or Path.cwd() != Path("/test")):
        raise RuntimeError("Requires the disposable bwrap/Xvfb environment")
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    cfg = Path("home/.config/dawlab9")
    cfg.mkdir(parents=True)
    (cfg/".a9").touch()
    (cfg/".nevernag").touch()
    (cfg/"instant.xml").write_text('<instant><no-memory-warning/><Main x="0" y="0" w="1920" h="1080" current-tab="editor"/><Editor edit-point="EditAtMouse" grid-type="GridTypeBeat" zoom="680" snap-mode="SnapOff" mouse-mode="MouseObject"/></instant>')
    (cfg/"config").write_text("""<Ardour>
<Config><Option name="hide-dummy-backend" value="0"/></Config>
<Extra><AudioMIDISetup><EngineStates>
<State backend="None (Dummy)" driver="Normal Speed" device="Silence" input-device="" output-device="" sample-rate="48000" buffer-size="1024" n-periods="0" input-latency="0" output-latency="0" lm-input="" lm-output="" active="1" use-buffered-io="0" midi-option="1 in, 1 out, Silence" lru="1"><MIDIDevices/></State>
</EngineStates></AudioMIDISetup></Extra></Ardour>""")
    source = Path("/test/Studio/Studio.ardour")
    cmd = ["/studio/start.sh", "-a", "-P", "-c", "startup-motion"]
    if mode == "open":
        seed = Path("/test/seed")
        seed.mkdir()
        lib = "/studio/lib/ardour9"
        env = dict(HOME=str(seed), LANG="C", PATH="/usr/bin:/bin", LD_LIBRARY_PATH=lib,
                   ARDOUR_DLL_PATH=lib, ARDOUR_DATA_PATH="/studio/share/ardour9",
                   ARDOUR_CONFIG_PATH="/studio/etc/ardour9", ARDOUR_BACKEND_PATH=lib+"/backends")
        with open("seed.log", "wb") as log:
            subprocess.run([lib+"/utils/dawlab9-new_session", "-m", "2", "-s", "48000", source.parent],
                           cwd=seed, env=env, stdout=log, stderr=log, check=True, timeout=20)
        cmd.append(source)
    else:
        cmd += ["-N", str(source.parent)]

    x = c.CDLL("libX11.so.6")
    xt = c.CDLL("libXtst.so.6")
    x.XOpenDisplay.restype = c.c_void_p
    d = c.c_void_p(x.XOpenDisplay(None))
    assert d
    scan = cfg/"plugin_metadata/scan_log"
    with open("gui.log", "wb") as log:
        proc = subprocess.Popen(cmd, stdout=log, stderr=log)
        try:
            start = time.monotonic()
            ready = None
            count = 0
            while time.monotonic()-start < 30:
                xt.XTestFakeMotionEvent(d, -1, 1430 + count % 160, 220 + count % 120, 0)
                x.XFlush(d)
                count += 1
                time.sleep(.001)
                if mode == "new" and not scan.exists() and count in (1500, 3600, 5700):
                    code = x.XKeysymToKeycode(d, x.XStringToKeysym(b"Return"))
                    for state in (1, 0):
                        xt.XTestFakeKeyEvent(d, code, state, 0)
                    x.XFlush(d)
                if proc.poll() is not None:
                    code = signal.Signals(-proc.returncode).name if proc.returncode < 0 else proc.returncode
                    raise RuntimeError(f"{mode} exited during startup: {code} at event {count}, scan_log={scan.exists()}")
                if ready is None and scan.exists() and source.is_file():
                    ready = time.monotonic()
                if ready and time.monotonic()-ready > 2.5:
                    break
            assert ready
            for letter in ("s", "q"):
                for state, keys in [(1, ("Control_L", letter)), (0, (letter, "Control_L"))]:
                    for key in keys:
                        code = x.XKeysymToKeycode(d, x.XStringToKeysym(key.encode()))
                        xt.XTestFakeKeyEvent(d, code, state, 0)
                        x.XFlush(d)
                        time.sleep(.05)
                time.sleep(.25)
            result = proc.wait(timeout=10)
            assert result == 0, f"{mode} exited with {result}"
            entries = ET.parse(scan).findall("PluginScanLogEntry[@type='LV2']")
            assert entries and all(e.get("scan-result") == "0" for e in entries)
            assert ET.parse(source).getroot().tag == "Session"
            assert ET.parse(source.with_name("instant.xml")).find("Editor") is not None
            print(f"PASS {mode}, {count} mouse events sent, {len(entries)} LV2, editor persisted, clean exit")
        except BaseException:
            subprocess.run(["magick", "import", "-window", "root", "failure.png"], check=False)
            print(Path("gui.log").read_text(errors="replace")[-950:])
            raise
        finally:
            if proc.poll() is None:
                proc.terminate()
                proc.wait(timeout=5)
            x.XCloseDisplay(d)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("studio", type=Path, nargs="?")
    parser.add_argument("--keep", type=Path)
    parser.add_argument("--mode", choices=("open", "new", "both"), default="both")
    parser.add_argument("--inside", help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.inside:
        inside(args.inside)
    else:
        if not args.studio or not __debug__:
            parser.error("Provide the DAW Lab installation path and enable assertions")
        for mode in ("open", "new") if args.mode == "both" else (args.mode,):
            if args.keep:
                folder = args.keep/mode
                folder.mkdir(mode=0o700, parents=True)
                isolated(args.studio.resolve(), folder, mode)
            else:
                with tempfile.TemporaryDirectory() as tmp:
                    isolated(args.studio.resolve(), Path(tmp), mode)
