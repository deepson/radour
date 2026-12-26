#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Test both bundled LV2 editors, without an add-on launcher or a UI search path."""
import argparse
import hashlib
import os
from pathlib import Path
import re
import subprocess as sp
import sys
import tempfile
import xml.etree.ElementTree as ET

HERE = Path(__file__).resolve().parent
# DSP hashes taken from candidate 60, before the two UI packages were added.
DSP = {"sapistaEQv2.lv2/eq10qs.so": "0b95e4b93cd6d00ade3de926cfc1b4c6a5fb865976385e4382610b3f33c6e8b5",
       "calf.lv2/calf.so": "2f427deeb979aa70825e0ae75693eb444d41a6fff7862433fa157389aed6bec3"}
TOOLS = {"Xvfb": "7a554e64e6d2321d3454ada906b44863b749cacf2d9dce61a14b7d4385f714cb",
         "xvfb-run": "715ba891f2a3318fff1433db6066257b38dcc2ce6f929b1b27fd74159f52e323"}
EDITORS = Path("share/dawlab/editors")
EQ = EDITORS / "eq10q/lv2/dawlab-eq10q-ui.lv2"
CALF = EDITORS / "calf/lv2/dawlab-compressor-ui.lv2"
HOST = Path("/opt/Студия 61")


def require(ok, why):
    if not ok:
        raise RuntimeError(why)


def verify(root, expected):
    for name, digest in expected.items():
        path = root / name
        require(path.resolve(strict=True) == path and hashlib.sha256(path.read_bytes()).hexdigest() == digest,
                f"unexpected binary {path}")


def prepare(kit, tools, temp):
    verify(kit / "lib/ardour9/LV2", DSP)
    verify(tools, TOOLS)
    for bundle, peer, proxy, gui in ((EQ, "eq10q-peer", "eq10q-external.so", "gui/eq10q_gui.so"),
                                     (CALF, "compressor-peer", "compressor-ui.so", "libcalflv2gui.so")):
        for name in ("manifest.ttl", peer, proxy, gui):
            file = kit / bundle / name
            require(file.is_file() and file.resolve() == file, f"missing bundled file {file}")
        require(os.access(kit / bundle / peer, os.X_OK), f"non-executable {peer}")
    for name, source in (("xcheck", HERE / "xcheck.cc"), ("scroll", HERE / "calf/scroll.cc")):
        sp.run(["/usr/bin/g++", "-std=c++17", "-Wall", "-Wextra", "-Werror", source,
                "-o", temp / name, "-lX11", "-lXtst"], cwd=temp, check=True, timeout=30,
               env={"HOME": str(temp), "PATH": "/usr/bin", "LC_ALL": "C"})


def isolate(kit, tools, temp):
    lib = "lib/ardour9"
    dummy = lib + "/backends/libdummy_audiobackend.so"
    cmd = ["/usr/bin/bwrap", "--unshare-all", "--new-session", "--die-with-parent", "--clearenv",
           "--cap-drop", "ALL", "--ro-bind", "/usr", "/usr", "--ro-bind", "/etc/fonts", "/etc/fonts",
           "--symlink", "usr/bin", "/bin", "--symlink", "usr/lib", "/lib", "--symlink", "usr/lib", "/lib64",
           "--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp", "--tmpfs", "/run", "--tmpfs", "/work",
           "--dir", "/work/home", "--perms", "0700", "--dir", "/work/runtime", "--chdir", "/work",
           "--dir", "/empty", "--dir", "/work/user-lv2"]
    for folder in ("/usr/share/calf", "/usr/lib/calf", "/usr/lib/lv2", "/usr/local/lib/lv2"):
        if Path(folder).is_dir():
            cmd += ["--tmpfs", folder]
    for part in ("start.sh", lib, "etc/ardour9", "share/ardour9", EDITORS):
        cmd += ["--ro-bind", kit / part, HOST / part]
    cmd += ["--tmpfs", HOST / lib / "backends", "--ro-bind", kit / dummy, HOST / dummy]
    for source, target in ((HERE.parent / "distribution/test_lv2_ui_host.py", "/fixture.py"),
                           (HERE / "studio.py", "/eq.py"), (HERE / "calf/studio.py", "/calf.py"),
                           (Path(__file__).resolve(), "/bundled.py"), (temp / "xcheck", "/xcheck"),
                           (temp / "scroll", "/scroll")):
        cmd += ["--ro-bind", source, target]
    for tool in TOOLS:
        cmd += ["--ro-bind", tools / tool, "/xbin/" + tool]
    env = dict(HOME="/work/home", PATH="/xbin:/usr/bin", LANG="C.UTF-8", XDG_RUNTIME_DIR="/work/runtime",
               XDG_SESSION_TYPE="x11", NO_AT_BRIDGE="1", GDK_BACKEND="x11", ARDOUR_NO_PATCHFILES="1",
               ARDOUR_DATA_PATH=HOST / "share/ardour9", ARDOUR_CONFIG_PATH=HOST / "etc/ardour9",
               ARDOUR_DLL_PATH=HOST / lib, ARDOUR_BACKEND_PATH=HOST / lib / "backends",
               DAWLAB_LV2_SANDBOX="1", DAWLAB_EQ_TRACE="1", DAWLAB_CALF_TRACE="1",
               DAWLAB_TEST_MODEL="compressor",
               LXVST_PATH="/empty", LADSPA_PATH="/empty", VST_PATH="/empty", VST3_PATH="/empty")
    for key, value in env.items():
        cmd += ["--setenv", key, value]
    cmd += ["--", "/xbin/xvfb-run", "-n", "235", "-s", "-screen 0 2200x1300x24 -nolisten tcp",
            "/usr/bin/python3", "-IB", "/bundled.py"]
    sp.run(cmd, check=True, timeout=110, cwd=temp, env={"PATH": "/usr/bin", "LC_ALL": "C"})


def check_windows(app, mode, env, eq, calf):
    expected = []
    plain = mode == "disabled"
    for family in ("eq10q", "compressor"):
        expected.append(("plugin_ui", "generic-" + family, "ardour_plugin_editor"))
        expected.append(("plugin_ui", "vendor-" + family, "ardour_plugin_editor") if plain else
                        (family + "-editor", "vendor-" + family, family + "-peer"))

    def windows():
        return sorted((role, title.split(":")[0], wm, size)
                      for role, title, wm, size in (row.split("\t") for row in eq.x("list").splitlines())
                      if role in ("plugin_ui", "eq10q-editor", "eq10q-generic",
                                  "compressor-editor", "compressor-generic") and min(map(int, size.split("x"))) > 40)

    eq.wait(app, lambda: [row[:3] for row in windows()] == sorted(expected), "wrong restored windows")
    root = Path("/proc") / str(app.pid)
    paths = [line for line in (root / "environ").read_bytes().split(b"\0") if line.startswith(b"LV2_PATH=")]
    require(paths == ([b"LV2_PATH=/work/user-lv2"] if "LV2_PATH" in env else []), "LV2_PATH changed")
    libs = (root / "maps").read_text()
    require("/libdummy_audiobackend.so" in libs and all(str(HOST / "lib/ardour9/LV2" / key) in libs for key in DSP),
            "missing stock DSP or Dummy")
    for name in ("libgtk-x11-2.0.so", "eq10q_gui.so", "libcalflv2gui.so"):
        require("/" + name not in libs, f"{name} loaded in Studio")
    for bundle, name in ((EQ, "eq10q-external.so"), (CALF, "compressor-ui.so")):
        require((str(HOST / bundle / name) in libs) == (not plain), f"wrong proxy {name}")
    print("PASS", mode, "LV2_PATH", paths, windows(), flush=True)
    if plain:
        sizes = {name: size for _, name, _, size in windows()}
        for family in ("eq10q", "compressor"):
            require(sizes["vendor-" + family] == sizes["generic-" + family], "Generic mismatch")
        require("EQ9 " not in eq.log() and "CALF10 " not in eq.log(), "external UI not disabled")
        return
    eq.wait(app, lambda: "EQ9 rate 48000" in eq.log() and "CALF10 shown native " in eq.log(), "UI not ready")
    for marker, bundle, peer, gui in (("EQ9", EQ, "eq10q-peer", "gui/eq10q_gui.so"),
                                      ("CALF10", CALF, "compressor-peer", "libcalflv2gui.so")):
        pid, = re.findall(marker + r" shown native pid=(\d+)", eq.log())
        folder = Path("/proc") / pid
        require((folder / "exe").resolve() == HOST / bundle / peer, "unexpected worker")
        loaded = (folder / "maps").read_text()
        require(str(HOST / bundle / gui) in loaded and "/libgtk-x11-2.0.so" in loaded and
                "/eq10qs.so" not in loaded and "/calf.so" not in loaded, "GUI isolation")
    threshold, knob, gain = (.125, .70, "0.0000") if mode == "first" else (2 ** -2.8, .72, "0.4000")
    stored = calf.saved("vendor")
    require(calf.near(stored, threshold), "unexpected saved threshold")
    eq.wait(app, lambda: calf.control(stored, knob) and calf.curve(stored)
            and f"EQ9 control {gain}" in eq.log(), "restored controls or graph")
    require("EQ9 write " not in eq.log() and "CALF10 write " not in eq.log(), "unsolicited write")


def values(eq, calf, steps):
    return calf.near(eq.saved_gain("vendor"), .2 * steps) and calf.near(calf.saved("vendor"), 2 ** (-3 + steps / 10))


def change(app, eq, calf, button, steps):
    gain = f"{.2 * steps:.4f}"
    threshold = 2 ** (-3 + steps / 10)
    offset = len(eq.log())
    eq.click("gain", button)
    eq.wait(app, lambda: f"EQ9 control {gain}" in eq.log()[offset:], "gain not returned")
    report = eq.log()[offset:]
    require(re.findall(r"EQ9 (write|echo|control) (-?[0-9.]+)", report)[:3] ==
            [(tag, gain) for tag in ("write", "echo", "control")], "wrong gain round trip")
    target = re.search(r"CALF10 shown native pid=\d+ xid=(\d+) xy=(\d+),(\d+)", eq.log()).groups()
    offset = len(eq.log())
    sp.run(["/scroll", *target, str(button)], check=True, timeout=3)
    # The knob's float32 log-scale rounding can differ from pow() in
    # Python. Check the theoretical step, then the exact host round trip.
    write = r"CALF10 write ([0-9.]+)"
    eq.wait(app, lambda: re.search(write, eq.log()[offset:]), "no Calf edit")
    actual = float(re.search(write, eq.log()[offset:])[1])
    require(calf.near(actual, threshold), "unexpected Calf increment")
    eq.wait(app, lambda: calf.control(actual, .7 + steps / 100) and calf.curve(actual),
            "Calf knob or graph did not follow Studio")
    report = eq.log()[offset:]
    callbacks = re.findall(r"CALF10 (write|host|control) ([0-9.]+)", report)
    require([tag for tag, _ in callbacks[:3]] == ["write", "host", "control"] and
            all(calf.exact(float(value), actual) for _, value in callbacks[:3]), "wrong Calf round trip")
    eq.x("save")
    eq.wait(app, lambda: values(eq, calf, steps), "saved values")
    require(eq.saved_gain("generic") == 0 and calf.near(calf.saved("generic"), .125), "other insert changed")
    require(calf.exact(calf.saved("vendor"), actual), "changed threshold in session")
    print(f"PASS wheel {button}, gain={gain} threshold={actual:.9g}, host echo, curve and XML", flush=True)


def inside():
    require(os.getenv("DAWLAB_LV2_SANDBOX") == "1" and os.getenv("DISPLAY") == ":235" and
            Path.cwd() == Path("/work") and Path.home() == Path("/work/home") and not Path("/dev/snd").exists()
            and "LV2_PATH" not in os.environ and not (HOST / "runtime").exists(), "private fixture only")
    sys.path.insert(0, "/")
    import eq
    import calf
    import fixture as f

    cases = [("eq10q", eq.URI, "external", "sapistaEQv2.lv2"),
             ("compressor", calf.URI, "external", "calf.lv2")]
    f.LIB = HOST / "lib/ardour9"
    os.environ["LD_LIBRARY_PATH"] = str(f.LIB)
    f.make_session(cases)
    del os.environ["LD_LIBRARY_PATH"]

    def ids():
        root = ET.parse(f.SESSION)
        return [(p.get("id"), p.get("unique-id")) for p in root.findall("Routes/Route/Processor")
                if p.get("unique-id") in (eq.URI, calf.URI)]

    original = ids()
    require(len(original) == 4 and len(set(original)) == 4, "expected four distinct processors")
    for mode in ("first", "reopen", "disabled"):
        env = dict(os.environ)
        if mode != "first":
            env["LV2_PATH"] = "/work/user-lv2"
        if mode == "disabled":
            env["DAWLAB_DISABLE_EXTERNAL_UI"] = "1"
        with eq.LOG.open("wb") as stream:
            app = sp.Popen([HOST / "start.sh", "-a", "-n", "-P", "-c", "lv2-probe", f.SESSION],
                           env=env, stdout=stream, stderr=stream)
            try:
                check_windows(app, mode, env, eq, calf)
                if mode == "first":
                    change(app, eq, calf, 4, 1)
                    change(app, eq, calf, 4, 2)
                elif mode == "reopen":
                    change(app, eq, calf, 5, 1)
                else:
                    eq.x("save")
                eq.x("quit")
                require(app.wait(timeout=15) == 0, "unclean shutdown")
                require(original == ids() and values(eq, calf, 2 if mode == "first" else 1)
                        and eq.saved_gain("generic") == 0 and calf.near(calf.saved("generic"), .125),
                        "changed processor identity or values")
                for issue in ("Corrupt UI", "Gtk-CRITICAL", "Gdk-CRITICAL", "Unable to locate image"):
                    require(issue not in eq.log(), issue)
                print("PASS", mode, "same processors, persisted settings, clean exit", flush=True)
            except Exception:
                print(eq.x("list"), eq.log()[-2600:], file=sys.stderr)
                raise
            finally:
                if app.poll() is None:
                    app.terminate()
                    app.wait(timeout=5)


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("kit", type=Path)
    folder = cli.add_mutually_exclusive_group(required=True)
    folder.add_argument("--local", type=Path, help="directory with testtools/usr/bin/Xvfb")
    folder.add_argument("--xbin", type=Path, help="directory with the pinned Xvfb tools")
    cli.add_argument("--check-only", action="store_true", help="check files and compile helpers only")
    args = cli.parse_args()
    kit = args.kit.resolve(strict=True)
    tools = (args.xbin or args.local / "testtools/usr/bin").resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="bundled-ui-", dir="/tmp") as work:
        temp = Path(work)
        prepare(kit, tools, temp)
        print("PASS unchanged candidate 60 DSP hashes, bundled files, Xvfb and XTest helpers", flush=True)
        if not args.check_only:
            isolate(kit, tools, temp)


if __name__ == "__main__":
    inside() if __file__ == "/bundled.py" else main()
