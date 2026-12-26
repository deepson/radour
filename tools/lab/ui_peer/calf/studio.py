# SPDX-License-Identifier: GPL-3.0-or-later
"""Runs only inside the private Studio test namespace."""
import os
from pathlib import Path
import re
import signal
import subprocess as sp
import sys
import struct
import time
import xml.etree.ElementTree as ET

import fixture as f

SLUG = os.environ["DAWLAB_TEST_MODEL"]
DE = SLUG == "deesser"
TRACE = "CALF11" if DE else "CALF10"
URI = "http://calf.sourceforge.net/plugins/" + SLUG.capitalize()
BASE = "/host/share/dawlab/editors/deesser/lv2" if os.environ.get("DAWLAB_TEST_BUNDLED") else "/optional"
PEER = Path(f"{BASE}/dawlab-{SLUG}-ui.lv2/{SLUG}-peer")
LOG = Path("/work/editor.log")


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


def saved(track, symbol="threshold"):
    root = ET.parse(f.SESSION)
    port = root.find(f"Routes/Route[@name='{track}-{SLUG}']/Processor[@unique-id='{URI}']//Port[@symbol='{symbol}']")
    return float(port.get("value"))


def saved_state():
    symbols = ("threshold", "f1_freq") if DE else ("threshold",)
    return tuple(struct.pack("f", saved(track, symbol))
                 for track in ("vendor", "generic") for symbol in symbols)


def windows():
    rows = []
    for line in x("list").splitlines():
        role, name, wm, size = line.split("\t")
        if name.split(":")[0] not in ("vendor-" + SLUG, "generic-" + SLUG):
            continue
        if role in ("plugin_ui", f"{SLUG}-editor", f"{SLUG}-generic") and min(map(int, size.split("x"))) > 40:
            rows.append((role, name.split(":")[0], wm, size))
    return sorted(rows)


def near(x, y):
    return abs(x - y) < 1e-6


def exact(a, b):
    return struct.pack("f", a) == struct.pack("f", b)


def control(value, normalized):
    return any(exact(float(v), value) and near(float(n), normalized)
               for v, n in re.findall(rf"{TRACE} control ([0-9.]+) range ([0-9.]+)", log()))


def graphs():
    return [(float(freq), float(gain)) for freq, gain in
            re.findall(r"CALF11 graph 48000 split ([0-9.]+) gain4500 ([0-9.]+)", log())]


def curve(value):
    if DE:
        return any(exact(freq, saved("vendor", "f1_freq")) for freq, _ in graphs())
    # At unity input above the knee with ratio 2:1, output = sqrt(threshold).
    return any(near(float(v), value) and near(float(y), value ** .5)
               for v, y in re.findall(rf"{TRACE} curve ([0-9.]+) at_unity ([0-9.]+)", log()))


def peer(app, kind):
    wait(app, lambda: f"{TRACE} shown {kind} " in log(), f"missing {kind}")
    pid, xid, cx, cy = re.search(rf"{TRACE} shown {kind} pid=(\d+) xid=(\d+) xy=(\d+),(\d+)", log()).groups()
    path = Path(f"/proc/{pid}")
    require((path / "exe").resolve() == PEER, "wrong peer")
    libs = (path / "maps").read_text()
    require("/libgtk-x11-2.0.so" in libs and "/calf.so" not in libs, "GTK isolation")
    require(("/libcalflv2gui.so" in libs) == (kind == "native"), "wrong UI")
    return int(pid), (xid, cx, cy)


def check(app, mode):
    generic = ("plugin_ui", f"generic-{SLUG}", "ardour_plugin_editor")
    expected = [generic]
    if mode == "plain":
        expected.append(("plugin_ui", f"vendor-{SLUG}", "ardour_plugin_editor"))
    else:
        role = f"{SLUG}-generic" if mode == "broken" else f"{SLUG}-editor"
        expected.append((role, f"vendor-{SLUG}", f"{SLUG}-peer"))

    # Studio can restore only a subset of the six windows after reopening.
    def matched():
        visible = [w[:3] for w in windows()]
        return visible == sorted(expected) or (DE and mode == "reopen" and visible == expected[1:])

    wait(app, matched, "unexpected plugin windows")
    libs = Path(f"/proc/{app.pid}/maps").read_text()
    require("/libdummy_audiobackend.so" in libs and "/calf.lv2/calf.so" in libs, "missing Dummy or DSP")
    require("/libgtk-x11-2.0.so" not in libs and "/libcalflv2gui.so" not in libs, "GTK2 in Studio")
    require((f"/{SLUG}-ui.so" in libs) == (mode != "plain"), "proxy selection")
    require("Corrupt UI" not in log(), "LV2 discovery error")
    if DE:
        for other in ("eq10q", "compressor"):
            wait(app, lambda: f"{other}-editor\tvendor-{other}:" in x("list"), f"lost {other} UI")
        print("PASS concurrent packaged Compressor and EQ10Q editors", flush=True)
    print("PASS", mode, windows(), flush=True)
    if mode == "plain":
        require(windows()[0][3] == windows()[1][3] and f"{TRACE} " not in log(), "stock generic mismatch")
        return
    pid, target = peer(app, "generic" if mode == "broken" else "native")
    # Calf maps PF_SCALE_GAIN to a 0..1 GtkRange. Check the actual knob
    # position, including the independent host value restored after reopening.
    low = .125
    high = 2 ** -2.9
    start, finish, pos, button = (high, low, .71, "5") if mode == "reopen" else (low, high, .70, "4")
    if mode == "broken":
        require(f"missing {SLUG.capitalize()} assets" in log(), "unexpected failure mode")
        pos = low
    require(near(saved("vendor"), start), "unexpected initial threshold")
    start = saved("vendor")
    wait(app, lambda: control(start, pos), "threshold not received by control")
    if mode != "broken":
        wait(app, lambda: curve(start), "initial transfer graph")
    require(f"{TRACE} write " not in log(), "host update fed back into Studio")
    sp.run(["/scroll", *target, button], check=True, timeout=3)
    wait(app, lambda: f"{TRACE} write " in log(), "threshold write")
    val = float(re.search(rf"{TRACE} write ([0-9.]+)", log())[1])
    if mode == "broken":
        require(not near(val, start), "fallback unchanged")
        finish = val
    require(near(val, finish), "wrong Calf knob step")
    after = .7 if mode == "reopen" else .71 if mode == "native" else finish
    wait(app, lambda: control(val, after), "no threshold echo")
    if mode != "broken":
        wait(app, lambda: curve(finish), "graph did not redraw")
        if not DE:
            print(f"PASS Calf graph: unity input -> {finish ** .5:.7f}", flush=True)
    require(re.search(rf"{TRACE} write .*{TRACE} host .*{TRACE} control ", log(), re.S), "missing callback")
    if DE and mode == "native":
        initial, gain = graphs()[-1]
        require(initial == 6000, "initial Split")
        xy = re.search(r"CALF11 split xy=(\d+),(\d+)", log()).groups()
        sp.run(["/scroll", target[0], *xy, "4"], check=True, timeout=3)
        wait(app, lambda: graphs()[-1][0] > initial, "Split not updated")
        split, changed = graphs()[-1]
        wait(app, lambda: "CALF11 split write " in log(), "no Split write")
        writes = re.findall(r"CALF11 split write ([0-9.]+)", log())
        require(len(writes) == 1 and exact(float(writes[0]), split), "inexact Split")
        require(changed < gain, "sidechain graph did not respond")
    x("save")
    wait(app, lambda: near(saved("vendor"), finish), "saved threshold")
    require(exact(saved("vendor"), val), "inexact saved threshold")
    if DE and mode == "native":
        require(exact(saved("vendor", "f1_freq"), split), "inexact saved Split")
        require(saved("generic", "f1_freq") == 6000, "other Split changed")
        print(f"PASS Split 6000 -> {split:.9g} Hz, gain4500 {gain:.9g} -> {changed:.9g}", flush=True)
    if DE and mode == "reopen":
        require(exact(graphs()[-1][0], saved("vendor", "f1_freq")), "lost Split")
    require(near(saved("generic"), low), "other insert changed")
    require(log().count(f"{TRACE} write ") == 1, "duplicate threshold change")
    print(f"PASS {mode} threshold {start:.9g} -> {val:.9g} -> host -> GtkRange {after:.9g} and XML", flush=True)
    if mode == "native":
        args = ["/signal", str(saved("generic")), str(saved("vendor"))]
        if DE:
            args.append(str(split))
        dsp = sp.check_output(args, text=True, timeout=10)
        print(dsp, end="", flush=True)
        if DE:
            gains = list(map(float, re.findall(r"sidechain gain4500 ([0-9.]+)", dsp)))
            require(len(gains) == 2 and near(gain, gains[0]) and near(changed, gains[1]), "DSP graph mismatch")
    if mode == "reopen":
        child = os.pidfd_open(pid)
        try:
            require(Path(f"/proc/{pid}/exe").resolve() == PEER,
                    "lost test process")
            signal.pidfd_send_signal(child, signal.SIGKILL)
        finally:
            os.close(child)
        pid, target = peer(app, "generic")
        wait(app, lambda: control(val, val), "lost threshold after crash")
        print("PASS state after worker loss", flush=True)
    sp.run(["/scroll", *target, "0"], check=True, timeout=3)
    wait(app, lambda: f"{TRACE} closed" in log() and not Path(f"/proc/{pid}").exists() and
         all(w[:3] == generic for w in windows()), "external close")
    for issue in ("Gtk-CRITICAL", "Gdk-CRITICAL", "Fontconfig error", "Unable to locate image"):
        require(issue not in log(), issue)


def main():
    if (__file__ != "/studio.py" or os.getenv("DAWLAB_LV2_SANDBOX") != "1" or
            Path.cwd() != Path("/work") or os.getenv("DISPLAY") != ":235"):
        raise RuntimeError("requires private bwrap/Xvfb")
    cases = [(SLUG, URI, "external", "calf.lv2")]
    if DE:
        cases += [("compressor", "http://calf.sourceforge.net/plugins/Compressor", "external", "calf.lv2"),
                  ("eq10q", "http://eq10q.sourceforge.net/eq/eq10qs", "external", "sapistaEQv2.lv2")]
    f.make_session(cases)
    sp.run(["/scroll"], check=True)
    if sys.argv[1] == "native":
        p = sp.run(["/signal"], text=True, capture_output=True, timeout=12)
        require(p.returncode == 0 and p.stderr.count(f"{TRACE} shown native") == 2, p.stderr[-900:])
        observed = re.findall(rf"{TRACE} control ([0-9.]+) range ([0-9.]+)", p.stderr)
        require(len(observed) == 2 and all(near(float(v), a) and near(float(n), b)
                for (v, n), (a, b) in zip(observed, [(0.25, 0.8), (0.0625, 0.6)])), p.stderr[-900:])
        print("PASS lazy start, show/hide, run + idle, host 0.25/0.0625 -> CalfKnob 0.8/0.6", flush=True)
    modes = ["native", "reopen"] if sys.argv[1] == "native" else [sys.argv[1]]
    snapshot = None
    for mode in modes:
        if mode == "reopen":
            require(saved_state() == snapshot, "session values changed during shutdown")
        with LOG.open("wb") as stream:
            app = sp.Popen(["/host/start.sh", "-a", "-n", "-P", "-c", "lv2-probe", f.SESSION],
                           stdout=stream, stderr=stream)
            try:
                check(app, mode)
                if mode == "native":
                    snapshot = saved_state()
                x("quit")
                require(app.wait(timeout=10) == 0, "Studio shutdown")
                print("PASS", mode, "clean Studio exit", flush=True)
            except Exception:
                print(x("list"), [l for l in log().splitlines() if TRACE in l][-10:], log()[-800:], file=sys.stderr)
                raise
            finally:
                if app.poll() is None:
                    app.terminate()
                    app.wait(timeout=5)


if __name__ == "__main__":
    main()
