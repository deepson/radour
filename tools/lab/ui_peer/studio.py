# SPDX-License-Identifier: GPL-3.0-or-later
"""Runs only inside the private Studio test namespace."""
import os
from pathlib import Path
import re
import signal
import subprocess as sp
import sys
import time
import xml.etree.ElementTree as ET

import fixture as f

URI = "http://eq10q.sourceforge.net/eq/eq10qs"
LOG = Path("/work/editor.log")
ADDON = os.getenv("EQ_TEST_ADDON")
UI = Path(ADDON) / "overlay/lv2" if ADDON else Path("/optional")
PEER = UI / "dawlab-eq10q-ui.lv2/eq10q-peer"


def x(*args):
    return sp.check_output(["/xcheck", *args], text=True, timeout=3)


def log():
    return LOG.read_text(errors="replace")


def require(condition, msg):
    if not condition:
        raise RuntimeError(msg)


def wait(app, test, reason):
    for _ in range(150):
        require(app.poll() is None, "Studio exited early")
        if test():
            return
        time.sleep(.08)
    raise RuntimeError(reason)


def saved_gain(track):
    root = ET.parse(f.SESSION)
    port = root.find(f"Routes/Route[@name='{track}-eq10q']/Processor[@unique-id='{URI}']//Port[@symbol='output_gain']")
    return float(port.get("value"))


def windows():
    rows = []
    for line in x('list').splitlines():
        role, name, wm, size = line.split("\t")
        if role in ("plugin_ui", "eq10q-editor", "eq10q-generic") and min(map(int, size.split("x"))) > 40:
            rows.append((role, name.split(":")[0], wm, size))
    return sorted(rows)


def click(control, button):
    cx, cy = re.search(rf"EQ9 target {control} (\d+) (\d+)", log()).groups()
    x("click", cx, cy, str(button))


def peer(app, native):
    kind = "native" if native else "generic"
    wait(app, lambda: f"EQ9 shown {kind}" in log(), f"missing {kind}")
    pid = int(re.search(rf"EQ9 shown {kind} pid=(\d+)", log())[1])
    path = Path(f"/proc/{pid}")
    require(path.joinpath("exe").resolve() == PEER, "wrong peer")
    libs = path.joinpath("maps").read_text()
    require("/libgtk-x11-2.0.so" in libs and "/eq10qs.so" not in libs, "GTK2 isolation")
    require(("/gui/eq10q_gui.so" in libs) == native, "wrong editor module")
    if native:
        require("/gui/private/libgtkmm-2.4.so.1" in libs, "gtkmm dependency")
    return pid


def check(app, mode):
    generic = ("plugin_ui", "generic-eq10q", "ardour_plugin_editor")
    expected = [generic]
    if mode == "plain":
        expected.append(("plugin_ui", "vendor-eq10q", "ardour_plugin_editor"))
    else:
        expected.append(("eq10q-generic" if mode == "broken" else "eq10q-editor", "vendor-eq10q", "eq10q-peer"))
    wait(app, lambda: [w[:3] for w in windows()] == sorted(expected), "unexpected plugin windows")
    libs = Path(f"/proc/{app.pid}/maps").read_text()
    require("/libdummy_audiobackend.so" in libs and "/sapistaEQv2.lv2/eq10qs.so" in libs,
            "missing Dummy or DSP")
    require("/libgtk-x11-2.0.so" not in libs and "/eq10q_gui.so" not in libs, "GTK2 leaked into Studio")
    require(("/eq10q-external.so" in libs) == (mode != "plain"), "proxy selection")
    require("Corrupt UI" not in log(), "LV2 discovery error")
    if ADDON:
        environ = Path(f"/proc/{app.pid}/environ").read_bytes().split(b"\0")
        previous = "~/.lv2:/usr/local/lib/lv2:/usr/lib/lv2" if mode == "native" else os.environ["LV2_PATH"]
        expected = f"{UI}:{previous}" if mode != "plain" else previous
        require(f"LV2_PATH={expected}".encode() in environ, "lost LV2 search path")
        print("PASS Studio LV2_PATH", expected, flush=True)
    print("PASS", mode, windows(), flush=True)
    if mode == "plain":
        require(windows()[0][3] == windows()[1][3] and "EQ9 " not in log(), "stock generic mismatch")
        return
    pid = peer(app, mode != "broken")
    if mode != "broken":
        wait(app, lambda: "EQ9 rate 48000" in log(), "sample rate")
    if mode == "reopen":
        wait(app, lambda: "EQ9 control 0.2000" in log(), "saved value not restored")
        # A forced loss of our own isolated GUI must leave this insert usable.
        child = os.pidfd_open(pid)
        try:
            require(Path(f"/proc/{pid}/exe").resolve() == PEER,
                    "lost test process")
            signal.pidfd_send_signal(child, signal.SIGKILL)
        finally:
            os.close(child)
        pid = peer(app, False)
        require(log().count("EQ9 control 0.2000") >= 2, "lost value on worker exit")
        print("PASS restored +0.2 dB and recovered after loss of GTK worker", flush=True)
    if mode == "native":
        click("gain", 4)
        wait(app, lambda: "EQ9 control 0.2000" in log(), "missing echo")
        require(re.search(r"EQ9 write 0.2000.*EQ9 echo 0.2000.*EQ9 control 0.2000", log(), re.S), "gain round trip")
        click("rta", 1)
        wait(app, lambda: "EQ9 spectrum 16432" in log(), "missing RTA")
        x("save")
        wait(app, lambda: abs(saved_gain("vendor") - .2) < 1e-5, "saved gain")
        require(saved_gain("generic") == 0, "another insert changed")
        print("PASS output_gain +0.2 dB -> Studio -> GTK2 + session, RTA 48000 Hz / 2049 bins", flush=True)
    if mode == "broken":
        click("slider", 4)
        wait(app, lambda: "EQ9 write " in log(), "no output from generic slider")
        val = re.search(r"EQ9 write (-?[0-9.]+)", log())[1]
        require(float(val) != 0, "generic gain unchanged")
        wait(app, lambda: f"EQ9 control {val}" in log(), "generic gain not echoed")
        print("PASS generic slider write and echo", val, flush=True)
        x("save")
        wait(app, lambda: abs(saved_gain("vendor") - float(val)) < .0001, "generic not saved")
        require("eq10q_gui.so" in log() and "switching to separate generic" in log(), "wrong failure path")
    x("close")
    wait(app, lambda: "EQ9 closed" in log() and not Path(f"/proc/{pid}").exists() and
         [w[:3] for w in windows()] == [generic], "external close")
    if mode == "native":
        require("EQ9 fft off" in log(), "analyzer left running")


def main():
    if (__file__ != "/studio.py" or os.getenv("DAWLAB_LV2_SANDBOX") != "1" or
            Path.cwd() != Path("/work") or os.getenv("DISPLAY") != ":235"):
        raise RuntimeError("requires private bwrap/Xvfb")
    f.make_session([("eq10q", URI, "external", "sapistaEQv2.lv2")])
    if sys.argv[1] == "native":
        p = sp.run(["/test_live"], text=True, capture_output=True, timeout=18)
        require(p.returncode == 0 and p.stderr.count("EQ9 control -4.2500") == 2 and
                p.stderr.count("EQ9 shown native") == 2, p.stderr[-900:])
        print("PASS lazy start, show/hide twice, idle, sparse URIDs, display loss, protocol", flush=True)
    modes = [sys.argv[1]]
    if modes == ["native"]:
        modes.append("reopen")
        if ADDON:
            modes.append("plain")
    for mode in modes:
        with LOG.open("wb") as stream:
            cmd = ["/host/start.sh"]
            env = dict(os.environ)
            if ADDON and mode != "plain":
                cmd = [Path(ADDON) / "start-eq10q", "--studio", "/host", "--"]
                if mode == "native":
                    env.pop("LV2_PATH")
            app = sp.Popen([*cmd, "-a", "-n", "-P", "-c", "lv2-probe", f.SESSION],
                           stdout=stream, stderr=stream, env=env)
            try:
                check(app, mode)
                if ADDON and mode == "plain":
                    require(abs(saved_gain("vendor") - .2) < 1e-5, "lost setting after rollback")
                x("quit")
                require(app.wait(timeout=10) == 0, "Studio shutdown")
                print("PASS", mode, "clean Studio exit", flush=True)
            except Exception:
                print(x("list"), log()[-1400:], file=sys.stderr)
                raise
            finally:
                if app.poll() is None:
                    app.terminate()
                    app.wait(timeout=5)


if __name__ == "__main__":
    main()
