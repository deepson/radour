#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Prepare a private Studio/ClickProbe run. No Windows host or X11 connection without --execute."""
import argparse
from contextlib import contextmanager
import json
import os
from pathlib import Path
import re
import subprocess as sp
import sys
import tempfile

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import build as fixture

sys.path.insert(0, str(HERE.parent / "wine_probe"))
import studio_runtime as runtime
from studio_runtime import require, runner

EXPECTED = "05cb0ec4408dbc3f258fb15b32b98e6414c5ec857dba05a83671134a1ec7e79d"
COMMON_BOOT = r"""
umask 077
ulimit -c 0
mkdir -p /tmp/.X11-unix /profile/test /empty
/xvfb :3 -screen 0 1920x1080x24 -nolisten tcp -noreset >&2 &
for n in {1..100}; do test ! -S /tmp/.X11-unix/X3 || break; sleep .025; done
test -S /tmp/.X11-unix/X3 && test ! -e /dev/snd || exit 3
touch /profile/private-xvfb
"$WINELOADER" wineboot.exe -i >&2
"$WINESERVER" -w
test -f "$WINEPREFIX/system.reg"
lib=/studio/lib/ardour9
export ARDOUR_DLL_PATH="$lib" ARDOUR_DATA_PATH=/studio/share/ardour9 ARDOUR_CONFIG_PATH=/studio/etc/ardour9
export DAWLAB_YABRIDGE_LIBDIR=/studio/runtime/yabridge
export DAWLAB_WINDOWS_DATA_HOME=/profile/share
"""
BOOT = COMMON_BOOT + r"""
export DAWLAB_WINDOWS_VST2=/probe/wrappers
LD_LIBRARY_PATH="$lib" "$lib/ardour-vst-scanner" -v /probe/wrappers/ClickProbe.so
exec /usr/bin/python3 -IB /probe/window.py
"""


def command(temp, studio, rt_snapshot=False):
    return private_command(temp, studio, BOOT, (
        (HERE / "studio_window.py", "/probe/window.py"),
        (temp / "fixture/ClickProbe.dll", "/probe/fixture/ClickProbe.dll"),
        (temp / "runtime/yabridge/libyabridge-chainloader-vst2.so", "/probe/wrappers/ClickProbe.so"),
        (temp / "config", "/probe/wrappers/yabridge.toml")),
        ("../fixture/ClickProbe.dll", "/probe/wrappers/ClickProbe.dll"), rt_snapshot)


def private_command(temp, studio, boot, bindings, link, rt_snapshot=False):
    base = runner.sandbox(temp, "isolated", 128, 128)
    cut = base.index("/runtime/wine")
    require(base[cut-2:cut] == ["--ro-bind", str(temp / "runtime/wine")], "unexpected sandbox")
    args = base[:cut-2] + base[base.index("--setenv"):base.index("--")]
    require("--unshare-all" in args and "--clearenv" in args and "--bind" not in args and
            "--new-session" in args and "--die-with-parent" in args, "unsafe sandbox")
    # Only the verified private copies, never the distribution's other runtimes.
    for src, dst in ((temp / "runtime", "/studio/runtime"), (temp / "x11", "/probe/x11"),
                     (HERE / "studio_create.lua", "/probe/create.lua"),
                     *bindings):
        args += ["--ro-bind", str(src), dst]
    for part in ("bin/ardour9-lua", "start.sh", "lib/ardour9", "share/ardour9", "etc/ardour9"):
        args += ["--ro-bind", str(studio / part), "/studio/" + part]
    lib = "lib/ardour9"
    dummy = lib + "/backends/libdummy_audiobackend.so"
    args += ["--tmpfs", "/studio/" + lib + "/backends",
             "--ro-bind", str(studio / dummy), "/studio/" + dummy,
             "--tmpfs", "/studio/" + lib + "/LV2",
             "--symlink", "/studio/runtime/yabridge", "/profile/share/yabridge",
             "--symlink", *link,
             "--dir", "/profile/test", "--chdir", "/profile/test"]
    for folder in ("/usr/lib", "/usr/local/lib", "/usr/lib64", "/usr/local/lib64"):
        for family in ("ladspa", "lv2", "vst", "lxvst", "linux_vst", "vst3", "clap"):
            system = Path(folder, family)
            if system.is_dir() and system.resolve() == system:
                args += ["--tmpfs", str(system)]
    for key in ("LADSPA", "LV2", "VST", "LXVST", "VST3", "CLAP"):
        args += ["--setenv", key + "_PATH", "/empty"]
    env = dict(PATH="/studio/runtime/yabridge:/studio/runtime/wine/bin:/usr/bin:/bin",
               WINELOADER="/studio/runtime/wine/bin/wine", WINESERVER="/studio/runtime/wine/bin/wineserver",
               ARDOUR_BACKEND_PATH="/studio/lib/ardour9/backends", LAB_CLICK_XVFB="studio",
               NO_AT_BRIDGE="1", LC_ALL="C.UTF-8", GDK_BACKEND="x11", XDG_SESSION_TYPE="x11")
    if rt_snapshot:
        env["LAB_RT_SNAPSHOT"] = "1"
    for key, value in env.items():
        args += ["--setenv", key, value]
    return args + ["--", "/bin/bash", "-euo", "pipefail", "-c", boot]


def validate(text, development):
    ids = re.findall(r"^LUA LCk1 (create|verify) ([0-9]+) ([.0-9]+)$", text, re.M)
    require(len(ids) == 2 and ids[0][0] == "create" and ids[1][0] == "verify" and ids[0][1] == ids[1][1]
            and float(ids[0][2]) == 1 and float(ids[1][2]) == .75, "Lua state or processor ID mismatch")
    saved_position = None
    for phase, gain in (("first", "0.5"), ("reopen", "0.75")):
        start, end = "GTK START " + phase + " ", "GTK DONE " + phase
        require(text.count(start) == text.count(end) == 1, "missing GTK phase")
        part = text.partition(start)[2].partition(end)[0]
        for field in ("'/probe/fixture/ClickProbe.dll'", "'individually, 64-bit'",
                      "'/studio/runtime/yabridge/libyabridge-vst2.so'",
                      "'/studio/runtime/yabridge/yabridge-host.exe'"):
            require(field in part, "missing bridge evidence: " + field)
        if development:
            require("5.1.1-72-g7529c2d6" in part, "wrong development bridge")
        clicks = re.findall(r"^CLICK window=(\d+,\d+) editor=(\d+,\d+) sent=(\d+,\d+) "
                            r"received=(\d+,\d+) pixels=25 bar=(\d+)$", part, re.M)
        expected = [("74,64", "68")] * 2 + [("286,64", "136") if phase == "first" else ("74,152", "204")]
        require(part.count("CLICK window=") == 3 and
                [(sent, bar) for _, _, sent, received, bar in clicks if sent == received] == expected and
                re.search(rf"GTK SAVED {phase} P-[0-9]+-{ids[0][1]} {re.escape(gain)}$", part, re.M),
                "incomplete GTK input or missing XML evidence")
        require(clicks[0] == clicks[1] and clicks[1][0] != clicks[2][0], "missing GTK movement")
        require(not saved_position or clicks[0][:2] == saved_position, "window position not restored")
        saved_position = clicks[2][:2]
    require(text.count("PASS Studio LCk1 ") == 1, "missing completion")


def inspect_rt(text, target):
    """Keep the original report even when no descendant was detected."""
    records = re.findall(r"^RT JSON (.+)$", text, re.M)
    require(len(records) == 1, "expected one RT snapshot")
    data = json.loads(records[0])
    with target.open("x", encoding="utf-8") as file:
        json.dump(data, file, ensure_ascii=False, indent=2, allow_nan=False)
        file.write("\n")
    first = text.partition("GTK SAVED first ")[2].partition("GTK DONE first")[0]
    hosts = re.findall(r"^RT HOSTS before=(\d+) after=(\d+) stable=(\d) dll_maps=(\d+)$", first, re.M)
    require("RT JSON " + records[0] in first and len(hosts) == 1, "RT evidence outside first GTK session")
    require(data["schema_version"] == 1 and data["scope"] == "linux_control_thread"
            and "thread_snapshot" in data, "missing asynchronous RT report")
    audio = data["audio"]
    block = audio["block_size_frames"]
    require(audio["sample_rate_hz"] == 48000 and type(block) is int and block > 0 and
            abs(audio["period_us"] - 1e6 * block / 48000) < 1e-5, "unexpected Dummy settings")
    snap = data["thread_snapshot"]
    require(snap["scope"] == "self_and_confirmed_descendants" and type(snap["incomplete"]) is bool
            and type(snap["limited"]) is bool and (not snap["limited"] or snap["incomplete"]),
            "invalid RT scope or flags")
    print(f"RT report {target} incomplete={snap['incomplete']} limited={snap['limited']}")
    for role in ("studio", "yabridge"):
        counts = snap[role]
        require(type(counts["processes"]) is int and counts["processes"] == 1,
                f"expected one {role} process, got {counts['processes']}")
        total = counts["other_policies"]
        require(type(total) is int and total >= 0, "invalid RT policy count")
        for policy in ("OTHER", "RR", "FIFO"):
            bucket = counts[policy]
            n, low, high = (bucket[key] for key in ("count", "priority_min", "priority_max"))
            require(type(n) is int and n >= 0 and (
                (not n and low is high is None) or
                (n and type(low) is int and type(high) is int and 0 <= low <= high <= 99)
            ), f"invalid {role} {policy} thread statistics")
            total += n
        require(total > 0, f"no threads in {role} process")
        print(f"RT {role} threads={total} FIFO={counts['FIFO']['count']} RR={counts['RR']['count']}")
    require(hosts[0][:3] == ("1", "1", "1") and hosts[0][3] in ("0", "1"),
            "no stable independent yabridge-host.exe.so descendant")


def capture(args, temp, env, log):
    # yabridge can reopen /dev/stderr. A regular file then has independent
    # write offsets and Studio output may overwrite whole bridge records.
    # One pipe keeps all writers in order, even after reopening the descriptor.
    with log.open("xb") as file:
        try:
            result = sp.run(args, cwd=temp, env=env, stdin=sp.DEVNULL, stdout=sp.PIPE,
                            stderr=sp.STDOUT, timeout=260)
        except sp.TimeoutExpired as error:
            file.write(error.stdout or b"")
            raise
        file.write(result.stdout)
    return result.returncode, result.stdout.decode(errors="replace")


def rt_target(log):
    return Path(str(log) + ".rt.json")


@contextmanager
def prepared(studio, xvfb, manifest_sha256, log, rt_snapshot=False):
    studio = studio.resolve(strict=True)
    require(not log.exists() and not log.is_symlink() and not log.resolve().is_relative_to(studio),
            "choose a new log outside Studio")
    target = rt_target(log)
    require(not rt_snapshot or (not target.exists() and not target.is_symlink()), "RT report already exists")
    require(runner.sha(studio / "SHA256SUMS") == manifest_sha256, "unexpected manifest")
    env = {"PATH": "/usr/bin:/bin", "LC_ALL": "C"}
    sp.run(["/usr/bin/sha256sum", "--check", "--strict", "--quiet", "SHA256SUMS"], cwd=studio,
           env=env, check=True, timeout=90)
    with tempfile.TemporaryDirectory(prefix="studio-click-") as work:
        temp = Path(work)
        runner.stage(xvfb, temp / "Xvfb", runner.XVFB_SHA, 0o755)
        development = runtime.verified(studio)[1] == runtime.DEVELOPMENT
        runtime.runtime(studio, temp)
        (temp / "passwd").write_text(f"probe:x:{os.getuid()}:{os.getgid()}:Probe:/profile:/bin/false\n")
        (temp / "group").write_text(f"probe:x:{os.getgid()}:\n")
        sp.run(["/usr/bin/gcc", "-std=c11", "-O2", "-Wall", "-Wextra", "-Werror", HERE / "studio_x11.c",
                "-o", temp / "x11", "-lXtst", "-lX11"], env=env, cwd=temp, check=True, timeout=20)
        sp.run([temp / "x11", "--selftest"], env=env, cwd=temp, check=True, timeout=5)
        yield studio, temp, env, development


def run(studio, xvfb, manifest_sha256, log, execute=False, rt_snapshot=False):
    with prepared(studio, xvfb, manifest_sha256, log, rt_snapshot) as (studio, temp, env, development):
        fixture.build(temp / "fixture")
        require(runner.sha(temp / "fixture/ClickProbe.dll") == EXPECTED, "unexpected DLL")
        (temp / "config").write_text('["ClickProbe.so"]\n')
        args = command(temp, studio, rt_snapshot)
        if not execute:
            print("PASS Studio manifest, runtime, Xvfb, LCk1, native logic and pixel oracle. No hosts started.")
            return
        code, text = capture(args, temp, env, log)
        for line in text.splitlines():
            if line.startswith(("LUA LCk1", "GTK ", "CLICK ", "WINDOW ", "PASS ", "RT HOSTS ")):
                print(line)
        if rt_snapshot and (code == 0 or "RT JSON " in text):
            inspect_rt(text, rt_target(log))
        require(code == 0, f"private run failed ({code}), see {log}")
        validate(text, development)
        print("PASS independent bridge and session evidence")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    for name in ("studio", "xvfb", "log"):
        cli.add_argument("--" + name, type=Path, required=True)
    cli.add_argument("--manifest-sha256", required=True)
    cli.add_argument("--execute", action="store_true")
    cli.add_argument("--rt-snapshot", action="store_true",
                     help="inspect live ClickProbe host on private Xvfb and write LOG.rt.json")
    run(**vars(cli.parse_args()))
