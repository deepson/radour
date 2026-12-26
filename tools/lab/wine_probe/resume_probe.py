#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Exercise remembered Studio starts, a real Dummy/Lua reload and forgetting, in a private namespace."""
import argparse
import hashlib
import importlib.util
import inspect
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("studio_runtime", Path(__file__).with_name("studio_runtime.py"))
studio_runtime = importlib.util.module_from_spec(spec)
spec.loader.exec_module(studio_runtime)
spec = importlib.util.spec_from_file_location("dawlab_session", HERE / "session_probe.py")
session = importlib.util.module_from_spec(spec)
spec.loader.exec_module(session)
runner = session.runner
require = runner.require

# Pinned launcher contract for box 47. A changed destination must never run the GUI.
START_SHA = "69c51d4a22fc10d3dc6e41f16f4a912c9bb4e9144065da7cde4747ac6a8fb6a1"
LUA_SHA = "be151102ccbcc39fb866ab12f212da02f123fd26c148aa283ac5fa98b9ae4786"
LIB = "/studio/lib/ardour9"
GUI = LIB + "/ardour-9.8.10"
BRIDGE = "/studio/runtime/yabridge"
WINE = "/studio/runtime/wine/bin/wine"
PREFIX = "/profile/wine"
DATA = "/profile/share"
DLL = PREFIX + "/drive_c/Program Files/VstPlugins/Gain.dll"
PHASES = ("create", "reopen", "forgotten")
ENV = {"PATH": "/usr/bin:/bin", "LC_ALL": "C.UTF-8"}


def entry(phase, env, wrapper):
    """Check the exact GUI input before launching anything which could set these paths."""
    active = phase != "forgotten"
    expected = {"HOME": "/profile", "XDG_DATA_HOME": DATA, "XDG_CONFIG_HOME": "/profile/config",
                "XDG_CACHE_HOME": "/profile/cache", "ARDOUR_DLL_PATH": LIB, "LD_LIBRARY_PATH": LIB,
                "ARDOUR_SELF": "/studio/start.sh", "DAWLAB_YABRIDGE_LIBDIR": BRIDGE,
                "LXVST_PATH": wrapper + ":/empty" if active else "/empty", "VST3_PATH": "/empty",
                "PATH": BRIDGE + ":" + WINE.rsplit("/", 1)[0] + ":/usr/bin:/bin" if active else "/usr/bin:/bin"}
    overlay = {"DAWLAB_WINDOWS_VST2": wrapper, "DAWLAB_WINDOWS_DATA_HOME": DATA,
               "WINEPREFIX": PREFIX, "WINELOADER": WINE, "WINESERVER": WINE + "server", "WINEDEBUG": "-all"}
    require(phase in PHASES and all(env.get(k) == v for k, v in expected.items()), "wrong Studio environment")
    actual = {k: v for k, v in env.items() if k.startswith(("WINE", "DAWLAB_WINDOWS_"))}
    require(actual == (overlay if active else {}), f"unexpected Windows overlay {actual}")


def receiver():
    # Mounted over only the final GUI program. The inherited environment is
    # never repaired or replayed by the probe. Lua takes over the same PID.
    phase = os.environ["LAB_RESUME_PHASE"]
    require(sys.argv == [GUI], "start passed arguments")
    wrapper = json.loads(Path("/tmp/sync.json").read_bytes())["scan"]["vst2"]
    entry(phase, os.environ, wrapper)
    require(Path(DATA, "user-marker").read_bytes() == b"unchanged", "lost data marker")
    print(f"RESUME_ENTRY|{phase}|{os.getpid()}|{os.environ['LXVST_PATH']}", flush=True)
    if phase == "create":
        subprocess.run([LIB + "/ardour-vst-scanner", "-v", wrapper + "/Gain.so"], check=True, timeout=60)
    if phase != "forgotten":
        os.execv(LIB + "/luasession", [LIB + "/luasession", "--", "/probe/session.lua", phase])


def start(phase, env, digest):
    remember = [LIB + "/dawlab-remember-windows", "--resume"]
    launch = [LIB + "/dawlab-launch-windows", "--wine", WINE, "--prefix", PREFIX,
              "--resume-confirmed", "--confirm-sha256", digest]
    seen = []
    with subprocess.Popen(["/studio/start.sh"], env={**env, "LAB_RESUME_PHASE": phase}) as child:
        # Only the direct child in this PID namespace. Both helpers exec in
        # place. A missed confirmation is insufficient evidence, never a pass.
        argv = Path(f"/proc/{child.pid}/cmdline")
        while child.poll() is None:
            try:
                args = argv.read_bytes().decode().rstrip("\0").split("\0")
            except (FileNotFoundError, ProcessLookupError):
                break
            for label, command in (("remember", remember), ("confirmed", launch)):
                if args[-len(command):] == command and (not seen or seen[-1] != label):
                    seen.append(label)
            try:
                child.wait(timeout=.002 if "confirmed" not in seen else .1)
            except subprocess.TimeoutExpired:
                pass
        require(child.wait() == 0, f"{phase} returned {child.returncode}")
        require(seen == (["remember"] if phase == "forgotten" else ["remember", "confirmed"]),
                f"missing or repeated launcher evidence for {phase}: {seen}")
        print(f"RESUME_EXIT|{phase}|{child.pid}|{','.join(seen)}", flush=True)


def drive():
    # Discard every bootstrap Wine setting. Only the installed launcher can
    # supply plugin paths, the Wine pair and the prefix on the two starts.
    env = {k: v for k, v in os.environ.items() if not k.startswith(("WINE", "DAWLAB_", "YABRIDGE_"))}
    env["PATH"] = "/usr/bin:/bin"
    selected = json.loads(Path("/tmp/sync.json").read_bytes())
    profile, digest = selected["profile"], selected["sha256"]
    path = Path(profile)
    require(selected["scan"] == {"vst2": str(path / "home/.vst/yabridge")}
            and (path / "home/.vst/yabridge/Gain.dll").resolve(strict=True) == Path(DLL)
            and hashlib.sha256(Path(DLL).read_bytes()).hexdigest() == GAIN_SHA, "unexpected Gain fixture")
    marker = Path(DATA, "user-marker")
    with marker.open("xb") as file:
        file.write(b"unchanged")

    def selection(action, *args):
        p = subprocess.run([LIB + "/dawlab-remember-windows", "--" + action, *args], env=env,
                           stdout=subprocess.PIPE, timeout=85)
        reply = json.loads(p.stdout)
        require(not p.returncode and reply["ok"] and reply["action"] == action, f"{action}: {reply}")
        return reply

    require(not selection("status")["remembered"], "prefix was not clean")
    saved = selection("remember", "--wine", WINE, "--prefix", PREFIX, "--confirm-sha256", digest)
    require(saved["remembered"] and saved["valid"] and saved["plugins"] == 1
            and all(saved[k] == selected[k] for k in ("root", "profile", "wine", "prefix", "sha256")),
            "remembered a different profile")
    print(f"RESUME_PIN|{digest}|{profile}", flush=True)
    for phase in PHASES[:2]:
        require(selection("status") == {**saved, "action": "status"}, "stale or changed selection")
        start(phase, env, digest)
    require(selection("forget")["changed"] and not selection("status")["remembered"], "forget failed")
    start("forgotten", env, digest)
    require(not selection("status")["remembered"] and not selection("forget")["changed"]
            and hashlib.sha256((path / "profile.json").read_bytes()).hexdigest() == digest
            and marker.read_bytes() == b"unchanged", "forget repinned or modified user data")


def script(is_receiver):
    constants = {name: globals()[name] for name in ("LIB", "GUI", "BRIDGE", "WINE", "PREFIX", "DATA",
                                                   "DLL", "PHASES")}
    constants["GAIN_SHA"] = runner.GAIN_SHA
    functions = (entry, receiver) if is_receiver else (start, drive)
    return ("#!/usr/bin/python3 -IB\nimport hashlib,json,os,subprocess,sys\nfrom pathlib import Path\n"
            + "".join(f"{key} = {value!r}\n" for key, value in constants.items())
            + "".join(inspect.getsource(f) + "\n" for f in (require, *functions))
            + 'require(os.environ["LAB_PROBE"] == "sandbox" and Path.cwd() == Path("/probe"), "sandbox required")\n'
            + functions[-1].__name__ + "()\n")


def sandbox(temp, studio):
    base = runner.sandbox(temp, "isolated", 128, 128)
    cmd = base[:base.index("/xvfb") + 1]
    require(cmd[-3:] == ["--ro-bind", str(temp / "Xvfb"), "/xvfb"] and cmd[0] == "/usr/bin/bwrap"
            and "--unshare-all" in cmd and "--clearenv" in cmd and "--bind" not in cmd, "runner layout changed")
    for item in ("lib", "etc", "share", "start.sh"):
        cmd += ["--ro-bind", str(studio / item), "/studio/" + item]
    for name, dest in (("runtime", "/studio/runtime"), ("probe/Gain64.dll", "/probe/fixture/Gain.dll"),
                       ("session.lua", "/probe/session.lua"), ("driver", "/probe/driver"),
                       ("receiver", GUI)):
        cmd += ["--ro-bind", str(temp / name), dest]
    env = {**ENV, "PATH": BRIDGE + ":/studio/runtime/wine/bin:/usr/bin:/bin",
           "HOME": "/profile", "XDG_DATA_HOME": DATA, "XDG_RUNTIME_DIR": "/profile/run",
           "XDG_CACHE_HOME": "/profile/cache", "XDG_CONFIG_HOME": "/profile/config",
           "WINEPREFIX": PREFIX, "WINELOADER": WINE, "WINESERVER": WINE + "server", "WINEDEBUG": "-all",
           "WINEDLLOVERRIDES": "mscoree,mshtml,winemenubuilder.exe=", "DISPLAY": ":3",
           "LAB_PROBE": "sandbox", "OPENSSL_CONF": "/dev/null"}
    for kind in ("lv2", "ladspa", "vst", "vst3", "lxvst", "clap"):
        for path in ("/usr/lib", "/usr/local/lib", "/usr/lib/x86_64-linux-gnu"):
            if (Path(path) / kind).is_dir():
                cmd += ["--tmpfs", path + "/" + kind]
        env[kind.upper() + "_PATH"] = "/empty"
    for key, value in env.items():
        cmd += ["--setenv", key, value]
    boot, cut, _ = session.BOOT.partition("profile=$(")
    require(cut and "DAWLAB_PROFILE_OK" in boot and "-nolisten tcp" in boot
            and "export " not in boot, "session bootstrap changed")
    return cmd + ["--chdir", "/probe", "--", "/bin/bash", "-euo", "pipefail", "-c",
                  boot + "exec /usr/bin/python3 -IB /probe/driver"]


def host_records(section, count):
    expected = {"library": BRIDGE + "/libyabridge-vst2.so", "host": BRIDGE + "/yabridge-host.exe",
                "plugin": DLL, "plugin type": "VST2", "wine prefix": PREFIX + " <overridden>",
                "hosting mode": runner.HOSTING["isolated"]}
    records = {}
    for ident, key, value in re.findall(r"^\d\d:\d\d:\d\d \[(Gain-[^\]]+)\] ([a-z ]+): +'([^'\n]*)'$", section, re.M):
        if key in expected:
            row = records.setdefault(ident, {})
            require(key not in row, "duplicate host field")
            row[key] = value
    require(len(records) == count and all(row == expected for row in records.values()),
            f"expected {count} complete Gain host records")
    return set(records)


def validate(log):
    uid = session.validate(log)
    pin, = re.findall(r"^RESUME_PIN\|([a-f0-9]{64})\|(/profile/share/dawlab9/windows/scan/[a-f0-9]{64}/rev-[a-f0-9]{32})$", log, re.M)
    rows = re.findall(r"^RESUME_.*$", log, re.M)
    require(len(rows) == 7 and rows[0].startswith("RESUME_PIN|"), "unexpected startup count")
    pids = []
    hosts = set()
    for i, phase in enumerate(PHASES):
        first, last = rows[1 + 2*i:3 + 2*i]
        _, _, pid, _ = first.split("|")
        route = "remember" if i == 2 else "remember,confirmed"
        path = "/empty" if i == 2 else pin[1] + "/home/.vst/yabridge:/empty"
        require(pid.isdecimal() and int(pid) > 1 and pid not in pids and
                first == f"RESUME_ENTRY|{phase}|{pid}|{path}" and last == f"RESUME_EXIT|{phase}|{pid}|{route}",
                f"unexpected handoff for {phase}")
        pids.append(pid)
        section = log.split(first + "\n", 1)[1].split(last, 1)[0]
        found = host_records(section, (2, 1, 0)[i])  # scanner + create, reload, ordinary
        require(hosts.isdisjoint(found), "repeated host identity")
        hosts.update(found)
        if i < 2:
            require(f"DAWLAB_DONE|{phase}\n" in section and f"DAWLAB_INSERT|{phase}|" in section
                    and f"'{DLL}'" in section, f"missing real Gain in {phase}")
        else:
            require("[Gain-" not in section and "DAWLAB_INSERT|" not in section, "unexpected host after forget")
    return {"insert": uid, "gain": 0.375, "profile": pin[1], "sha256": pin[0], "pids": pids,
            "hosts": sorted(hosts)}


def probe(studio, manifest_sha256, out, xvfb, execute=False):
    studio = studio.resolve(strict=True)
    require(not out.resolve().is_relative_to(studio), "choose a new output directory outside Studio")
    for name in ("lib", "lib/ardour9", "etc", "share"):
        require((studio / name).is_dir() and not (studio / name).is_symlink(), "linked installation path")
    for name in ("start.sh", "SHA256SUMS", GUI.removeprefix("/studio/")):
        runner.regular(studio / name)
    require(runner.sha(studio / "SHA256SUMS") == manifest_sha256 and
            runner.sha(studio / "start.sh") == START_SHA, "unexpected package or starter")
    for key in ("launch_windows", "remember_windows", "scan_windows", "windows_vst"):
        helper = studio / "lib/ardour9" / ("dawlab-" + key.replace("_", "-"))
        runner.regular(helper)
        require(runner.sha(helper) == runner.sha(HERE.parent / "distribution" / (key + ".py")),
                f"unexpected {key} helper")
    subprocess.run(["/usr/bin/sha256sum", "--check", "--strict", "--quiet", "SHA256SUMS"],
                   cwd=studio, env=ENV, check=True)
    out.mkdir(mode=0o700)
    out = out.resolve(strict=True)
    with tempfile.TemporaryDirectory(dir=out, prefix="stage-") as directory:
        temp = Path(directory)
        runner.stage(xvfb, temp / "Xvfb", runner.XVFB_SHA, 0o755)
        runner.stage(HERE / "session.lua", temp / "session.lua", LUA_SHA)
        files = studio_runtime.runtime(studio, temp)
        runner.controls(temp, 128)
        (temp / "passwd").write_text(f"probe:x:{os.getuid()}:{os.getgid()}:Probe:/profile:/bin/false\n")
        (temp / "group").write_text(f"probe:x:{os.getgid()}:\n")
        for name in ("driver", "receiver"):
            (temp / name).write_text(script(name == "receiver"))
            (temp / name).chmod(0o700)
        cmd = sandbox(temp, studio)
        report = {"schema": 1, "executed": False, "manifest": manifest_sha256, "runtime_files": files,
                  "gain_sha256": runner.GAIN_SHA, "gui": "receiver"}
        if execute:
            trace = out / "probe.log"
            try:
                process = subprocess.run(cmd, cwd=temp, env=ENV, stdin=subprocess.DEVNULL, timeout=240,
                                         stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
            except subprocess.TimeoutExpired as e:
                trace.write_bytes(e.stdout or b"")
                raise
            trace.write_bytes(process.stdout)
            process.check_returncode()
            report.update(validate(process.stdout.decode(errors="replace")), executed=True)
        (out / "report.json").write_text(json.dumps(report, indent=2) + "\n")
        return report


def options(argv=None):
    cli = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    cli.add_argument("--studio", type=Path, required=True)
    cli.add_argument("--manifest-sha256", required=True)
    cli.add_argument("--xvfb", type=Path, required=True)
    cli.add_argument("--out", type=Path, required=True)
    cli.add_argument("--execute", action="store_true")
    return cli.parse_args(argv)


if __name__ == "__main__":
    try:
        print(json.dumps(probe(**vars(options())), indent=2))
    except (OSError, ValueError, KeyError, subprocess.SubprocessError) as error:
        raise SystemExit(f"resume_probe failed: {error.returncode if isinstance(error, subprocess.CalledProcessError) else error}")
