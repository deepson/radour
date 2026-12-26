#!/usr/bin/python3 -I
# SPDX-License-Identifier: GPL-3.0-or-later
"""One real editor, shared scan cache, two synthetic Windows profiles and a native control."""
import argparse
import configparser
import hashlib
import json
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import sys
import tempfile
import time
import xml.etree.ElementTree as ET


ROOT = Path("/studio")
LIB = ROOT / "lib/ardour9"
HELPER = LIB / "dawlab-windows-vst"
HOME = Path("/test/home")
DATA = Path("/test/data")
WINE = Path("/test/bin/wine")
CONFIG = HOME / ".config/dawlab9/config"
POLICY = CONFIG.with_name("plugin-hosts.ini")
SESSION = Path("/test/Studio/Studio.ardour")
RESUME = CONFIG.with_name("windows-resume-" + hashlib.sha256(bytes(ROOT)).hexdigest() + ".json")
PREFIX = {"qxalp": Path("/test/alpha"), "qxbet": Path("/test/beta")}
CONTROL = "qxnat"
NATIVE = {"plugin-path-lxvst": "/test/user/VST2:/test/ещё один/VST2",
          "plugin-path-vst3": "/test/user/VST3:/test/ещё один/VST3"}
STARTUP_POLLS = 180
SCAN = "Профиль Windows VST"
HOSTS = "Запуск плагинов"
MANAGER = "Управление плагинами"


def fake(args):
    # Only the Wine/yabridge boundary is a fixture. The real scan, remember,
    # launcher, scanner, editor and their file formats all remain in use.
    parser = argparse.ArgumentParser(allow_abbrev=False)
    parser.add_argument("action", choices=("sync", "status"))
    for name in ("root", "prefix", "profile", "wine", "vst2"):
        parser.add_argument("--" + name, type=Path, required=name != "vst2")
    opts = parser.parse_args(args)
    assert Path("/test/isolated").exists() and opts.root == ROOT and opts.wine == WINE
    assert not (ROOT / "runtime").exists() and not os.access(WINE, os.X_OK)
    name, = [name for name, prefix in PREFIX.items() if opts.prefix == prefix]
    profile = opts.profile
    assert profile.parent == storage(name) and profile.name.startswith("rev-")
    target = opts.prefix / "drive_c/VST2" / (name + ".dll")
    assert target.read_bytes() == b"inert"
    folder = profile / "home/.vst/yabridge"
    wrapper = folder / (name + ".so")
    server = WINE.with_name("wineserver")
    env = dict(WINEPREFIX=str(opts.prefix), WINELOADER=str(WINE), WINESERVER=str(server))
    info = dict(profile=str(profile), plugins=1, scan={"vst2": str(folder)})
    manifest = dict(**info, root=str(ROOT), environment=env, targets=[str(target)])
    if opts.action == "sync":
        assert opts.vst2 == target.parent
        profile.mkdir(mode=0o700)
        folder.mkdir(parents=True)
        shutil.copyfile("/test/" + name + ".so", wrapper)
        wrapper.with_suffix(".dll").symlink_to(target)
        (profile / "profile.json").write_text(json.dumps(manifest))
        reply = manifest
    else:
        assert json.loads((profile / "profile.json").read_bytes()) == manifest
        assert wrapper.read_bytes() == Path("/test", wrapper.name).read_bytes()
        bridge = ROOT / "runtime/yabridge"
        values = dict(platform=True, wine=[str(WINE), str(server)], prefix={}, profile=info,
                      yabridge=list(map(str, (bridge / "yabridgectl", bridge, bridge / "yabridge-host.exe"))))
        reply = dict(root=str(ROOT), static_ok=True, dry_run=True,
                     checks={key: dict(ok=True, value=v) for key, v in values.items()})
    print(json.dumps(reply))


def storage(name):
    key = hashlib.sha256(b"\0".join(map(bytes, (ROOT, PREFIX[name], WINE)))).hexdigest()
    return DATA / "dawlab9/windows/scan" / key


def current(name):
    return json.loads((storage(name) / "current.json").read_bytes())


# This scanner-only descriptor uses Ardour's own VeSTige ABI. The trace
# distinguishes a fresh plugin probe from reuse of a serialized index.
STUB = r"""
#include "ardour/vestige/vestige.h"
#include <stdio.h>
#include <string.h>
#include <stdlib.h>

static intptr_t dispatch(AEffect *fx, int op, int idx, intptr_t val, void *ptr, float arg) {
    switch (op) {
        case effGetEffectName: case effGetProductString: strcpy(ptr, NAME); return 1;
        case effGetVendorString: strcpy(ptr, "Lab"); return 1;
        case effGetVstVersion: return 2400;
        case effGetPlugCategory: return kPlugCategEffect;
        case effOpen: case effClose: return 1;
        default: return 0;
    }
}
static void copy(AEffect *fx, float **in, float **out, int n) {
    if (n > 0) for (int c = 0; c < 2; ++c) memmove(out[c], in[c], n * sizeof(float));
}
AEffect *VSTPluginMain(audioMasterCallback host) {
    static struct { AEffect fx; unsigned char padding[64]; } stub = {
        { .magic = kEffectMagic, .dispatcher = dispatch, .numPrograms = 1,
          .numInputs = 2, .numOutputs = 2, .flags = effFlagsCanReplacing,
          .uniqueID = ID, .version = 1, .processReplacing = copy }
    };
    FILE *f = fopen("/test/probes", "a");
    if (f) {
        const char *p = getenv("WINEPREFIX");
        fprintf(f, "%s %s\n", NAME, p ? p : "-");
        fclose(f);
    }
    return &stub.fx;
}
"""


def prepare():
    if (__file__ != "/scenario.py" or Path.cwd() != Path("/test") or os.getenv("HOME") != str(HOME)
            or not Path("/test/isolated").is_file() or not os.getenv("DISPLAY", "").startswith(":")):
        raise RuntimeError("Requires the private Xvfb/Dummy namespace")
    assert not Path("/dev/snd").exists() and not (ROOT / "runtime").exists()
    assert [f.name for f in (LIB / "backends").iterdir()] == ["libdummy_audiobackend.so"]
    assert HELPER.read_bytes() == Path(__file__).read_bytes()
    assert not CONFIG.exists() and not os.access(LIB / "dawlab-installer", os.X_OK)
    for folder in ("/usr/lib/ladspa", "/usr/lib/vst3", "/usr/lib/lv2"):
        assert not Path(folder).exists() or not any(Path(folder).iterdir()), folder
    for i, name in enumerate((CONTROL, *PREFIX), 1):
        subprocess.run(["cc", "-std=c11", "-I/include", "-shared", "-fPIC", "-Werror",
                        "-DID=" + str(1299999000 + i), '-DNAME="' + name + '"',
                        "-x", "c", "-", "-o", name + ".so"], input=STUB.encode(), check=True, timeout=15)
    seed = Path("/test/seed")
    seed.mkdir()
    env = dict(LV2_PATH=str(LIB / "LV2"), HOME=str(seed), LANG="C", PATH="/usr/bin:/bin", LD_LIBRARY_PATH=str(LIB),
               ARDOUR_DLL_PATH=str(LIB), ARDOUR_DATA_PATH=str(ROOT / "share/ardour9"),
               ARDOUR_CONFIG_PATH=str(ROOT / "etc/ardour9"), ARDOUR_BACKEND_PATH=str(LIB / "backends"))
    with open("seed.log", "wb") as log:
        subprocess.run([LIB / "utils/dawlab9-new_session", "-m", "2", "-s", "48000", SESSION.parent],
                       cwd=seed, env=env, stdout=log, stderr=log, check=True, timeout=30)
    assert SESSION.is_file()
    state = '<instant><no-memory-warning/><Main x="0" y="0" w="1920" h="1080" current-tab="editor"/></instant>'
    SESSION.with_name("instant.xml").write_text(state.replace("</instant>", '<Editor zoom="105" left-frame="0" playhead="0"/></instant>'))
    CONFIG.parent.mkdir(parents=True)
    for name in (".a9", ".nevernag"):
        CONFIG.with_name(name).touch()
    CONFIG.with_name("instant.xml").write_text(state)
    config = ET.fromstring("""<Ardour>
<Config><Option name="hide-dummy-backend" value="0"/></Config>
<Extra><AudioMIDISetup><EngineStates>
<State backend="None (Dummy)" driver="Normal Speed" device="Silence" input-device="" output-device="" sample-rate="48000" buffer-size="1024" n-periods="0" input-latency="0" output-latency="0" lm-input="" lm-output="" active="1" use-buffered-io="0" midi-option="1 in, 1 out, Silence" lru="1"><MIDIDevices/></State>
</EngineStates></AudioMIDISetup></Extra></Ardour>""")
    options = dict(NATIVE)
    options.update({"discover-plugins-on-start": "1", "try-autostart-engine": "1", "use-vst3": "0"})
    for key, value in options.items():
        ET.SubElement(config.find("Config"), "Option", name=key, value=value)
    ET.ElementTree(config).write(CONFIG, encoding="utf-8")
    for value in NATIVE.values():
        for path in value.split(":"):
            Path(path).mkdir(parents=True)
    shutil.copyfile(CONTROL + ".so", "/test/user/VST2/" + CONTROL + ".so")
    WINE.parent.mkdir()
    for path in (WINE, WINE.with_name("wineserver")):
        path.write_text("inert")
        path.chmod(0o600)
    POLICY.write_text("[Policy]\nversion=1\ngeneration=00acb062-c023-438e-834a-e791c5769222\n"
                      f"[Defaults]\nhost=Auto\nwine={WINE}\nprefix={PREFIX['qxalp']}\ndxvk=false\nvkd3d=false\n")


def exercise(proc, x, xt, d, key):
    ui = runpy.run_path("/test/test_gui_inserts.py")["Mixer"](proc, x, xt, d, key, legacy=False)
    project = SESSION.read_bytes()

    def snapshot(name):
        if Path("evidence").exists() and shutil.which("magick"):
            subprocess.run(["magick", "import", "-window", "root", name + ".png"], timeout=8, check=True)

    def dialog(title):
        return ui.window(lambda w: w.title == title, title)

    def closed(title):
        ui.wait(lambda: all(w.title != title for w in ui.windows()), f"close {title}")

    def menu(steps):
        ui.click(325, 12)
        ui.window(lambda w: abs(w.x - 308) < 12 and w.h > 400, "Окна")
        key("End")
        for _ in range(steps):
            key("Up")
        key("Return")
        return dialog(HOSTS if steps == 10 else MANAGER)

    def button(win, px, bottom):
        ui.click(win.x + px, win.y + win.h - bottom)

    def ready(win, px, bottom=59):
        pix = ui.pixels(win.x + px - 28, win.y + win.h - bottom - 7, 56, 14)
        return sum(v > 155 for v in pix[1::4]) > 20

    modules = {CONTROL: Path("/test/user/VST2/qxnat.so")}
    checks = []
    issues = []
    pinned = None
    live_seconds = None

    def startup(win, px):
        # The status wraps onto one or two lines depending on the action.
        def row():
            for dy in (66, 82, 98):
                if ready(win, px, win.h - dy):
                    return dy
        ui.click(win.x + px, win.y + ui.wait(row, "startup controls"))

    def profile(name, sync=False, register=False, forget=False):
        nonlocal pinned
        prefs = configparser.ConfigParser(interpolation=None)
        prefs.read(POLICY)
        host = menu(10)
        if prefs["Defaults"]["prefix"] != str(PREFIX[name]):
            ui.click(host.x + 185, host.y + 164)
            key("Control_L+a")
            for letter in str(PREFIX[name]):
                key("slash" if letter == "/" else letter)
            key("Control_L+Return")
            closed(HOSTS)
            prefs.read(POLICY)
            assert prefs["Defaults"]["prefix"] == str(PREFIX[name])
            menu(10)
        key("Alt_L+s")
        win = dialog(SCAN)
        if forget:
            assert RESUME.exists()
            startup(win, 345)
            ui.wait(lambda: not RESUME.exists(), "forgotten")
        else:
            key("space")
            ui.wait(lambda: ready(win, 180), "post-install preview")
            if sync:
                before = current(name) if (storage(name) / "current.json").exists() else None
                button(win, 180, 59)
                ui.wait(lambda: (storage(name) / "current.json").exists() and current(name) != before,
                        "new revision", 8)
            ui.wait(lambda: ready(win, 395), "active revision")
            info = current(name)
            folder = Path(info["scan"]["vst2"])
            if sync:
                modules[name if not before else "update"] = folder / (name + ".so")
            if register:
                button(win, 385, 59)
                prompt = dialog("Добавить обёртки в поиск Ardour?")
                ui.move(1355, 678)
                prompt = dialog(prompt.title)
                snapshot("registration")
                button(prompt, prompt.w - 85, 20)
                closed(prompt.title)
                notice = ui.window(lambda w: 200 < w.w < 1100 and 80 < w.h < 300 and not w.title, "notice")
                key("Return")
                ui.wait(lambda: notice not in ui.windows(), "registration complete")
                pinned = str(folder)
            startup(win, 70)
            ui.wait(lambda: RESUME.exists() and json.loads(RESUME.read_bytes())["sha256"] == info["sha256"],
                    "remembered " + name, 6)
        ui.wait(lambda: ready(win, 45), "helper finished")
        snapshot("forget" if forget else "saved-" + name)
        key("Escape")
        closed(SCAN)
        key("Escape")
        closed(HOSTS)

    def verify_paths():
        expected = dict(NATIVE)

        tree = ET.parse(CONFIG)
        for k, value in expected.items():
            actual = tree.find(f"Config/Option[@name='{k}']").get("value")
            allowed = [value]
            if pinned and k == "plugin-path-lxvst":
                allowed.append(value + ":" + pinned)
            assert actual in allowed, (k, actual, allowed)
        assert SESSION.read_bytes() == project

    def restart(phase, argument=False):
        ui.close()
        verify_paths()
        if phase == "registered":
            path = ET.parse(CONFIG).find("Config/Option[@name='plugin-path-lxvst']")
            assert path.get("value") == NATIVE["plugin-path-lxvst"] + ":" + pinned
        cmd = [ROOT / "start.sh"]
        if argument:
            cmd.append(SESSION)
        with open(phase + ".log", "wb") as log:
            ui.proc = subprocess.Popen(cmd, stdout=log, stderr=log)
        if not argument:
            ui.wait(lambda: any(w.title == "Недавние сессии" for w in ui.windows()), "recent sessions", 15)
            assert CONFIG.with_name("recent").read_text().splitlines() == ["Studio", str(SESSION.parent)]
            recent = dialog("Недавние сессии")
            ui.click(recent.x + 168, recent.y + 49)
            button(recent, recent.w - 58, 29)
            closed(recent.title)
        ui.wait(lambda: any(w.w == 1920 and "Studio" in w.title for w in ui.windows()), "editor", 18)
        time.sleep(.6)
        verify_paths()

    def indices():
        cache = {}
        for file in (HOME / ".cache/dawlab9/vst").glob("*.v2i"):
            tree = ET.parse(file)
            path = Path(tree.getroot().attrib["binary"])
            assert path in modules.values() and path not in cache, path
            desc, = tree.findall("VST2Info")
            assert desc.attrib["name"] == path.stem
            assert int(desc.attrib["id"]) == 1299999001 + (CONTROL, *PREFIX).index(path.stem)
            cache[path] = (file.name, file.stat().st_mtime_ns, hashlib.sha256(file.read_bytes()).hexdigest())
        return cache

    def inspect(phase, expected):
        m = menu(11)
        # Match the revision directory, not just the filename. A second
        # installation of the same plugin has the same ID and filename.
        ui.click(m.x + 130, m.y + 119)
        rows = {}
        for label, path in [("empty", None), *modules.items()]:
            query = "qxzzz"
            if path:
                query = path.stem if label == CONTROL else path.parents[3].name[4:12]
                assert sum(query in str(p) for p in modules.values()) == 1
            ui.click(m.x + 65, m.y + 42)
            key("Control_L+a")
            for ch in query:
                key(ch)
            ui.click(m.x + 490, m.y + 73)
            ui.move(1300, 715)
            if path:
                snapshot(phase + "-" + label)
            # A selected row has a blue highlight. Stale rows keep the
            # filename but have no active host action or plugin metadata.
            pixel = ui.pixels(m.x + 655, m.y + 72, 10, 2)
            selected = sum(v > 120 for v in pixel[1::4]) > 15
            active = ready(m, 290, m.h - 22)
            if not path:
                assert not selected and not active, "empty filter matched a plugin"
                continue
            assert not active or selected
            if selected and not active:
                icon = ui.pixels(m.x + 272, m.y + 64, 16, 18)
                assert sum(r > 230 and g > 120 and b < 100
                           for b, g, r in zip(icon[::4], icon[1::4], icon[2::4])) > 6, (phase, label)
            rows[label] = "active" if active else "stale" if selected else "absent"
            if active:
                ui.click(m.x + 272, m.y + 22)
                dialog(HOSTS)
                key("Escape")
                closed(HOSTS)
        key("Control_L+w")
        closed(MANAGER)
        assert rows[CONTROL] == "active"
        if expected:
            assert rows[expected] == "active"
        log = ET.parse(CONFIG.parent / "plugin_metadata/scan_log")
        logged = set()
        for item in log.getroot():
            if item.get("type") == "LV2":
                continue
            path = Path(item.get("path"))
            assert item.get("type") == "LXVST" and path in modules.values(), item.attrib
            assert item.get("scan-result") == "0", path
            logged.add(path)
        cache = indices()
        for name, state in rows.items():
            if state == "active":
                assert modules[name] in logged and modules[name] in cache
            if name not in (CONTROL, expected) and state != "absent":
                issues.append((phase, name, state))
        checks.append(dict(phase=phase, expected=expected, rows=rows, live_seconds=live_seconds,
                           modules={k: str(v) for k, v in modules.items()},
                           indices={str(k): v for k, v in cache.items()},
                           log=list(map(str, sorted(logged))), probes=Path("probes").read_text().splitlines()))
        Path("observations.json").write_text(json.dumps(checks, indent=2))
        print(phase, rows, flush=True)
        return cache

    def install(name):
        # Model only the result of an installation while the DAW is open.
        dest = PREFIX[name] / "drive_c/VST2"
        dest.mkdir(parents=True)
        (dest / (name + ".dll")).write_bytes(b"inert")

    try:
        # First distinguish automatic overlays from persistent registration.
        install("qxalp")
        profile("qxalp", sync=True)
        restart("alpha")
        started = time.monotonic()
        print("Keeping the same Alpha editor open for at least 60 seconds", flush=True)
        while time.monotonic() - started < 61:
            assert ui.proc.poll() is None
            time.sleep(.5)
        live_seconds = round(time.monotonic() - started, 2)
        first = inspect("alpha", "qxalp")
        assert Path("probes").read_text().splitlines() == ["qxnat -", "qxalp /test/alpha"]
        install("qxbet")
        profile("qxbet", sync=True)
        restart("beta")
        second = inspect("beta", "qxbet")
        probes = Path("probes").read_bytes()
        assert probes.decode().splitlines()[-1] == "qxbet /test/beta"
        pin = RESUME.read_bytes()
        restart("argument", argument=True)
        inspect("argument", None)
        assert RESUME.read_bytes() == pin
        restart("resume")
        resumed = inspect("resume", "qxbet")
        assert second[modules["qxbet"]] == resumed[modules["qxbet"]]
        profile("qxalp")
        restart("return")
        back = inspect("return", "qxalp")
        assert first[modules["qxalp"]] == back[modules["qxalp"]]
        assert Path("probes").read_bytes() == probes
        print("PASS  argument bypass, resume and return reused both indexes", flush=True)

        # New revision, identical file and ID. This time explicitly add
        # its scan directory to the persisted native preferences as well.
        profile("qxalp", sync=True, register=True)
        restart("registered")
        registered = inspect("registered", "update")
        assert modules["update"] != modules["qxalp"]
        assert registered[modules["update"]][0] != first[modules["qxalp"]][0]
        assert Path("probes").read_bytes() == probes + b"qxalp /test/alpha\n"
        profile("qxbet")
        restart("switch")
        inspect("switch", "qxbet")
        pin = RESUME.read_bytes()
        restart("pinned-argument", argument=True)
        inspect("pinned-argument", None)
        assert RESUME.read_bytes() == pin
        profile("qxbet", forget=True)
        restart("reset")
        last = inspect("reset", None)
        ui.close()
        verify_paths()
        assert not RESUME.exists()
        assert first[modules[CONTROL]] == last[modules[CONTROL]]
        assert all("CRITICAL" not in p.read_text(errors="replace") for p in Path.cwd().glob("*.log"))
        print("PASS  registration, native control, original paths, reset and clean exit", flush=True)
        for state in ("stale", "active"):
            extra = [(phase, label) for phase, label, actual in issues if state == actual]
            if extra:
                print("Unexpected", state, "rows", extra, flush=True)
        if not Path("report-only").exists():
            assert not issues, "Other Windows revisions remain in Plugin Manager"
    finally:
        if ui.proc.poll() is None:
            snapshot("end")
            ui.proc.terminate()
            ui.proc.wait(timeout=8)


def isolated(studio, tools, folder, args):
    # The standard run_isolated binds the entire installation. Use the same
    # /check.py X11 harness but expose just these read-only components, with
    # the installed profile tools, a fake low-level bridge and no runtime.
    here = Path(__file__).resolve()
    (folder / "runtime").mkdir(mode=0o700)
    (folder / "home").mkdir(mode=0o700)
    (folder / "isolated").touch(mode=0o600)
    (folder / "disabled").touch(mode=0o600)
    if args.report_only:
        (folder / "report-only").touch()
    if args.keep:
        (folder / "evidence").touch()
    mock = folder / "fake"
    shutil.copyfile(here, mock)
    mock.chmod(0o755)
    dummy = folder / "only-dummy"
    dummy.mkdir()
    shutil.copyfile(studio / "lib/ardour9/backends/libdummy_audiobackend.so", dummy / "libdummy_audiobackend.so")
    shutil.copyfile(tools / "test_gui_inserts.py", folder / "test_gui_inserts.py")
    env = dict(HOME=str(HOME), LANG="ru_RU.UTF-8", LC_ALL="ru_RU.UTF-8", XDG_RUNTIME_DIR="/test/runtime",
               XDG_DATA_HOME=str(DATA), LADSPA_PATH="/empty", VST_PATH="/empty", VST3_PATH="/empty", LXVST_PATH="/empty",
               PATH="/xbin:/usr/bin", GDK_BACKEND="x11", ARDOUR_BACKEND_PATH=str(LIB / "backends"),
               LV2_PATH=str(LIB / "LV2"), XDG_SESSION_TYPE="x11", PYTHONDONTWRITEBYTECODE="1")
    cmd = ["bwrap", "--die-with-parent", "--unshare-net", "--unshare-pid", "--unshare-ipc", "--clearenv",
           "--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp", "--tmpfs", "/run",
           "--bind", folder, "/test", "--chdir", "/test"]
    for entry in ("/usr", "/etc", "/bin", "/lib", "/lib64"):
        if Path(entry).exists():
            cmd += ["--ro-bind", entry, entry]
    for part in ("etc", "lib", "share", "start.sh"):
        cmd += ["--ro-bind", studio / part, ROOT / part]
    cmd += ["--ro-bind", dummy, LIB / "backends", "--ro-bind", mock, HELPER,
            "--ro-bind", tools / "test_gui.py", "/check.py", "--ro-bind", here, "/scenario.py"]
    cmd += ["--ro-bind", folder / "disabled", LIB / "dawlab-installer"]
    cmd += ["--dir", "/empty", "--ro-bind", tools.parents[1] / "libs/ardour/ardour/vestige", "/include/ardour/vestige"]
    cmd += ["--tmpfs", LIB / "LV2"]
    for sub in ("a-comp.lv2", "a-delay.lv2", "reasonablesynth.lv2"):
        cmd += ["--ro-bind", studio / "lib/ardour9/LV2" / sub, LIB / "LV2" / sub]
    for base in ("/usr/lib", "/usr/local/lib", "/usr/lib64", "/usr/local/lib64"):
        for sub in ("ladspa", "lv2", "vst", "lxvst", "linux_vst", "vst3", "clap"):
            path = Path(base, sub)
            if path.is_dir() and path.resolve() == path:
                cmd += ["--tmpfs", path]
    for name in ("xvfb-run", "Xvfb"):
        src = shutil.which(name)
        if not src:
            raise RuntimeError(f"Missing {name} in PATH")
        cmd += ["--ro-bind", src, "/xbin/" + name]
    for k, v in env.items():
        cmd += ["--setenv", k, v]
    cmd += ["xvfb-run", "-a", "-n", "225", "-s", "-screen 0 1920x1080x24 -nolisten tcp",
            "dbus-run-session", "--", "python3", "-B", "/check.py", "--inside", ROOT]
    # Keep the error concise. /check.py already prints the inner traceback.
    result = subprocess.run(cmd, timeout=360)
    if result.returncode:
        raise SystemExit(f"Private editor test failed ({result.returncode})")


def main():
    here = Path(__file__).resolve()
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("studio", type=Path, default=here.parent.parent.parent.parent / "DAW-Lab-Linux-47", nargs="?")
    parser.add_argument("--tools", type=Path, default=here.parent, help="Directory with the integrated GUI test helpers")
    parser.add_argument("--keep", type=Path, help="New directory for the synthetic session, logs and Xvfb evidence")
    parser.add_argument("--report-only", action="store_true", help="Report extra manager rows without failing on them")
    if not __debug__:
        parser.error("Tests require assertions")
    args = parser.parse_args()
    if args.keep:
        args.keep.mkdir(mode=0o700)
        isolated(args.studio.resolve(), args.tools.resolve(), args.keep.resolve(), args)
    else:
        with tempfile.TemporaryDirectory() as temp:
            isolated(args.studio.resolve(), args.tools.resolve(), Path(temp), args)


if __name__ == "__main__":
    if Path(__file__) == HELPER:
        sys.exit(fake(sys.argv[1:]))
    else:
        main()
