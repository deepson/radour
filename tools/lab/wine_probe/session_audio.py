#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Compare the DAW's native and yabridge LGp1 session exports with an independent PCM reference."""
import argparse
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import re
import runpy
import struct
import subprocess
import sys
import tempfile
import wave

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("studio_runtime", Path(__file__).with_name("studio_runtime.py"))
studio_runtime = importlib.util.module_from_spec(spec)
spec.loader.exec_module(studio_runtime)
spec = importlib.util.spec_from_file_location("session_probe", HERE / "session_probe.py")
session = importlib.util.module_from_spec(spec)
spec.loader.exec_module(session)
runner, require = session.runner, session.require
pcm = runpy.run_path(str(HERE.parent / "test_pcm.py"))
RATE, FRAMES = pcm["RATE"], pcm["FRAMES"]
CASES = ("live", "restored", "repeat", "bypass-pcm", "empty")
LEVELS = {"Anna": (0.25, 0.75), "Boris": (0.5, 0.125)}
ENV = {"PATH": "/usr/bin:/bin", "LC_ALL": "C.UTF-8"}
NATIVE_BOOT = r"""
umask 077
ulimit -c 0
mkdir -p /profile/test /empty
lib=/studio/lib/ardour9
export ARDOUR_DLL_PATH="$lib" ARDOUR_DATA_PATH=/studio/share/ardour9 ARDOUR_CONFIG_PATH=/studio/etc/ardour9
export LXVST_PATH=/probe/native
LD_LIBRARY_PATH="$lib" "$lib/ardour-vst-scanner" -v "$LXVST_PATH/Gain.so"
"""


def stimulus(path, multi=False):
    # A pulse on the very first left sample and another on the right at frame
    # 17. Distinct signed 24-bit sequences, a long gap and a partial last block.
    samples = [0] * (FRAMES * 2)
    samples[0], samples[2 * 17 + 1] = 1 << 21, -(1 << 20)
    for i in range(1024, FRAMES):
        if not 36000 <= i < 60000:
            samples[2 * i] = ((i * 93427 + 71) % 4000001) - 2000000
            samples[2 * i + 1] = ((i * 37139 + 5) % 3000017) - 1500008
    with wave.open(str(path), "wb") as stream:
        stream.setparams((2, 3, RATE, FRAMES, "NONE", "not compressed"))
        stream.writeframes(b"".join(v.to_bytes(3, "little", signed=True) for v in samples))
    # Integer numerators stay below 2**24. Both dry and wet values are exact
    # binary32 fractions, independently of any code in the gain fixture.
    dry = struct.pack(f"<{len(samples)}f", *(x / (1 << 23) for x in samples))
    if multi:
        # Two stereo tracks contribute one channel each. Both automation
        # transitions are wholly inside the silent interval of the stimulus.
        pair = tuple(LEVELS.values())
        wet = struct.pack(f"<{len(samples)}f", *(x * pair[i % 2][i // 2 >= 60000] / (1 << 23)
                                               for i, x in enumerate(samples)))
    else:
        wet = struct.pack(f"<{len(samples)}f", *(3 * x / (1 << 26) for x in samples))
    return {"live": wet, "restored": wet, "repeat": wet, "empty": bytes(len(wet)), "bypass-pcm": dry}


def sandbox(temp, studio, host, group=None):
    require(host in ("native", "yabridge"), "invalid host")
    require(group is None or group in (("native",) if host == "native" else ("isolated", "shared")),
            "invalid host group")
    base = runner.sandbox(temp, "isolated", 128, 128)
    if host == "native":
        # Stop after the system mounts and synthetic user. No display, bridge
        # binaries, DLL or Wine runtime is needed by the native control.
        args = base[:base.index("/etc/group") + 1]
        require(args[-3:] == ["--ro-bind", str(temp / "group"), "/etc/group"], "runner layout changed")
        args += ["--chdir", "/probe", "--ro-bind", str(temp / "probe/ProbeNative.so"), "/probe/native/Gain.so"]
        for sub in ("etc", "lib", "share", "bin"):
            args += ["--ro-bind", str(studio / sub), "/studio/" + sub]
        env = {**ENV, "HOME": "/profile", "XDG_DATA_HOME": "/profile/share",
               "XDG_CACHE_HOME": "/profile/cache", "XDG_CONFIG_HOME": "/profile/config",
               "XDG_RUNTIME_DIR": "/profile/run", "LAB_PROBE": "sandbox"}
        boot = NATIVE_BOOT
    else:
        args = base[:base.index("--")]
        args += ["--ro-bind", str(studio), "/studio"]
        env = {"PATH": "/studio/runtime/yabridge:/studio/runtime/wine/bin:/usr/bin:/bin",
               "WINELOADER": "/studio/runtime/wine/bin/wine",
               "WINESERVER": "/studio/runtime/wine/bin/wineserver", "LC_ALL": "C.UTF-8"}
        boot, cut, _ = session.BOOT.partition("for phase in create reopen; do")
        require(cut and "DAWLAB_PROFILE_OK" in boot and "ardour-vst-scanner" in boot, "session setup changed")
    require("--unshare-all" in args and "--clearenv" in args and "--bind" not in args, "unsafe runner setup")
    lua = "session_audio_multi.lua" if group else "session_audio.lua"
    for src, dst in ((HERE / lua, "session_audio.lua"),
                     (HERE / "session_audio_driver.py", "driver.py"),
                     (HERE.parent / "perf/export_start_routes.py", "wire.py"),
                     (temp / "input.wav", "input.wav")):
        args += ["--ro-bind", str(src), "/probe/" + dst]
    for family in ("lv2", "ladspa", "vst", "vst3", "lxvst", "clap"):
        for lib in ("/usr/lib", "/usr/local/lib", "/usr/lib/x86_64-linux-gnu"):
            if (Path(lib) / family).is_dir():
                args += ["--tmpfs", lib + "/" + family]
        env[family.upper() + "_PATH"] = "/empty"
    env.update(AUDIO_PROBE_HOST=host, ARDOUR_EXPORT_FORMATS_PATH="/profile/test/preset")
    if group:
        env["AUDIO_PROBE_GROUP"] = group
    for key, value in env.items():
        args += ["--setenv", key, value]
    shell = "{\n" + boot + "\n} >&2\nexec /usr/bin/python3 -IB /probe/driver.py"
    return args + ["--", "/bin/bash", "-euo", "pipefail", "-c", shell]


def check_windows_pair(body, group):
    wrapper, = re.findall(r"^AUDIO_MAP\|[\w-]+\|(.+/Gain\.so)$", body, re.M)
    require(wrapper.startswith("/profile/"), "non-profile VST path")
    expected = {"hosting mode": runner.HOSTING[group], "plugin type": "VST2",
                "config from": str(Path(wrapper).with_name("yabridge.toml")) + ', section "Gain.so"',
                "plugin": "/profile/wine/drive_c/Program Files/VstPlugins/Gain.dll",
                "host": "/studio/runtime/yabridge/yabridge-host.exe",
                "library": "/studio/runtime/yabridge/libyabridge-vst2.so",
                "wine prefix": "/profile/wine <overridden>"}
    records = {}
    for ident, key, value in re.findall(r"^\d\d:\d\d:\d\d \[(Gain-[^\]]+)\] ([a-z ]+): +'([^'\n]*)'$", body, re.M):
        if key in expected:
            row = records.setdefault(ident, {})
            require(key not in row, "duplicate plugin startup field")
            row[key] = value
    require(len(records) == 2 and all(r == expected for r in records.values()),
            f"expected two verified {group} bridge instances")
    return set(records)


def verify_shared_host(body, name, snapshots, previous):
    rows = re.findall(r"^DUO_SHARED\|([\w-]+)\|(\d+)\|(\d+)$", body, re.M)
    require(len(rows) == 1 and rows[0][0] == name, f"missing shared host identity for {name}")
    _, pid, started = rows[0]
    identity = {"pid": int(pid), "start_ticks": int(started)}
    require(min(identity.values()) > 0, "invalid shared host identity")
    if name in snapshots:
        require(snapshots[name] == [identity["pid"]], "shared process disagrees with barrier")
    else:
        require("* Writing " in body, "shared host not observed during CLI export")
    # Only the client that started the persistent group receives its Wine
    # stderr stream. Attaching a new client does not start another host.
    finished = body.count("Finished initializing '/profile/wine/drive_c/Program Files/VstPlugins/Gain.dll'")
    startup = body.count("[lab-gain-probe] Group host is up and running")
    if identity != previous:
        require(startup == 1 and finished == 2, f"unverified shared host startup for {name}")
    else:
        require(startup == 0 and finished in (0, 2), f"inconsistent shared host reuse for {name}")
    return identity


def check_pair(log, phases, group):
    ids = {}
    rows = re.findall(r"^DUO_INSERT\|(\w+)\|(\w+)\|(\d+)\|(\d+)\|([.\d]+)\|([.\d]+)$", log, re.M)
    require([(r[0], r[1]) for r in rows] == [(p, name) for p in phases for name in LEVELS],
            "missing or reordered paired insert")
    for phase, name, uid, plugin, start, end in rows:
        require(plugin == str(0x4c477031) and (float(start), float(end)) == LEVELS[name],
                f"wrong {name} automation after {phase}")
        require(ids.setdefault(name, uid) == uid, f"changed {name} insert ID")
    require(len(set(ids.values())) == 2, "duplicate insert ID")
    snapshots = re.findall(r"^DUO_HOSTS\|(\w+)\|([\d,]*)$", log, re.M)
    require([p for p, _ in snapshots] == phases, "missing or repeated host snapshot")
    counts = {}
    for phase, pids in snapshots:
        values = list(map(int, pids.split(","))) if pids else []
        require(values == sorted(set(values)) and all(i > 0 for i in values), "invalid PID sample")
        require(len(values) == {"native": 0, "isolated": 2, "shared": 1}[group], "wrong host count")
        counts[phase] = values
    return {"inserts": ids, "host_pids": counts}


def check_log(log, host, group=None):
    phases = ["seed", "create", "reopen", "bypass"]
    require(re.findall(r"^DAWLAB_DONE\|(\w+)$", log, re.M) == phases, "incomplete Lua phases")
    if group:
        result = check_pair(log, phases[1:], group)
    else:
        inserts = re.findall(r"^DAWLAB_INSERT\|(\w+)\|(\d+)\|(\d+)\|([.\d]+)$", log, re.M)
        require(len(inserts) == 3, "missing insert records")
        result = inserts[0][1]
        require(inserts == [(p, result, str(0x4c477031), "0.375") for p in phases[1:]], "insert state changed")
        latency = re.findall(r"^DAWLAB_LATENCY\|(\w+)\|(\d+)$", log, re.M)
        require(latency == [(phase, "0") for phase in phases[1:]], "missing or nonzero reported latency")
    children = phases + list(CASES[1:])
    boundaries = re.findall(r"^AUDIO_(BEGIN|END)\|([\w-]+)$", log, re.M)
    require(boundaries == [(tag, name) for name in children for tag in ("BEGIN", "END")],
            "incomplete child process sequence")
    previous = None
    clients = set()
    for name in children:
        _, mark, body = log.partition("AUDIO_BEGIN|" + name + "\n")
        body, end, _ = body.partition("AUDIO_END|" + name + "\n")
        require(mark and end and "AUDIO_BEGIN|" not in body, "missing child process " + name)
        if name != "seed":
            require("AUDIO_MAP|" + name + "|" in body, "missing module mapping for " + name)
        if name in CASES[1:]:
            require("* Done." in body, "export did not complete " + name)
        if host == "yabridge" and name != "seed":
            if group:
                current = check_windows_pair(body, group)
                require(not current.intersection(clients), "repeated yabridge instance identity")
                clients.update(current)
            if group == "shared":
                previous = verify_shared_host(body, name, result["host_pids"], previous)
                result.setdefault("shared_host", {})[name] = previous
            else:
                require("Finished initializing '/profile/wine/drive_c/Program Files/VstPlugins/Gain.dll'" in body,
                        "missing Windows host for " + name)
    if host == "yabridge":
        require(log.count("DAWLAB_PROFILE_OK") == 1, "profile verification failed")
        if not group:
            require(session.validate(log) == result, "wrong Windows insert")
    else:
        require("yabridge-host.exe" not in log and "Gain.dll" not in log, "bridge in native control")
    return result


def check_stream(raw, dest, reference):
    cursor = 0
    data = {}
    for case in CASES:
        size, = struct.unpack_from("<I", raw, cursor)
        cursor += 4
        require(0 < size <= FRAMES * 8 + 65536 and cursor + size <= len(raw), "invalid WAV packet")
        path = dest / (case + ".wav")
        with path.open("xb") as f:
            f.write(raw[cursor:cursor + size])
        cursor += size
        actual = pcm["payload"](path, "float")
        expected = reference[case]
        if expected != actual:
            offset = next(i for i, pair in enumerate(zip(expected, actual)) if pair[0] != pair[1])
            frame, ch = divmod(offset // 4, 2)
            raise ValueError(f"{case}: PCM mismatch at frame {frame}, channel {ch + 1}")
        data[case] = actual
    require(cursor == len(raw), "unexpected output after last WAV")
    return data


def run(studio, manifest_sha256, out, xvfb=None, native_only=False, execute=False, multi=False):
    studio = studio.resolve(strict=True)
    require(native_only or xvfb is not None, "provide the pinned --xvfb for yabridge")
    require(not out.resolve().is_relative_to(studio), "choose a new directory outside Studio")
    require(runner.sha(studio / "SHA256SUMS") == manifest_sha256, "unexpected manifest")
    subprocess.run(["/usr/bin/sha256sum", "--check", "--strict", "--quiet", "SHA256SUMS"],
                   cwd=studio, env=ENV, check=True)
    out.mkdir(mode=0o700)
    out = out.resolve(strict=True)
    hosts = ["native"] if native_only else (["native", "isolated", "shared"] if multi else ["native", "yabridge"])
    results = {"schema": 2 if multi else 1, "executed": False, "hosts": {}, "manifest": manifest_sha256,
               "rate": RATE, "frames": FRAMES, "gain": LEVELS if multi else 0.375}
    with tempfile.TemporaryDirectory(dir=out, prefix="stage-") as directory:
        temp = Path(directory)
        if not native_only:
            runner.stage(xvfb, temp / "Xvfb", runner.XVFB_SHA, 0o755)
            results["runtime_files"] = studio_runtime.runtime(studio, temp)
            (temp / "isolated.toml").write_text('["Gain.so"]\n')
        _, idx = runner.controls(temp, 128)
        results["fixtures"] = {name: idx["sha256"][name] for name in ("ProbeNative.so", "Gain64.dll")}
        (temp / "passwd").write_text(f"probe:x:{os.getuid()}:{os.getgid()}:Probe:/profile:/bin/false\n")
        (temp / "group").write_text(f"probe:x:{os.getgid()}:\n")
        reference = stimulus(temp / "input.wav", multi)
        results["input_sha256"] = runner.sha(temp / "input.wav")
        native = None
        for mode in hosts:
            host = "native" if mode == "native" else "yabridge"
            group = mode if multi else None
            args = sandbox(temp, studio, host, group)
            if not execute:
                continue
            print(f"Testing {mode} on Dummy", flush=True)
            dest = out / mode
            dest.mkdir()
            trace = dest / "probe.log"
            # yabridge opens its own handle to stderr. Keep it on a pipe so
            # independent file offsets cannot overwrite earlier log entries.
            try:
                process = subprocess.run(args, cwd=temp, env=ENV, stdin=subprocess.DEVNULL,
                                         capture_output=True, timeout=300)
            except subprocess.TimeoutExpired as e:
                trace.write_bytes(e.stderr or b"")
                raise
            trace.write_bytes(process.stderr)
            process.check_returncode()
            # Retain all returned WAVs even when a separate host-evidence
            # check fails. No success report is written until both agree.
            data = check_stream(process.stdout, dest, reference)
            state = check_log(trace.read_text(errors="replace"), host, group)
            if host == "native":
                native = data
            else:
                require(native == data, "cross-host PCM difference")
            state = state if multi else {"insert": state}
            results["hosts"][mode] = {**state, "latency_samples": 0,
                                      "pcm_sha256": {k: hashlib.sha256(v).hexdigest() for k, v in data.items()}}
        results["executed"] = execute
    (out / "report.json").write_text(json.dumps(results, indent=2, sort_keys=True) + "\n")
    return results


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    cli.add_argument("--studio", type=Path, required=True)
    cli.add_argument("--xvfb", type=Path)
    cli.add_argument("--manifest-sha256", required=True)
    cli.add_argument("--out", type=Path, required=True)
    cli.add_argument("--native-only", action="store_true")
    cli.add_argument("--multi", action="store_true", help="two automated tracks, isolated and shared hosts")
    cli.add_argument("--execute", action="store_true")
    try:
        print(json.dumps(run(**vars(cli.parse_args())), indent=2))
    except (ValueError, KeyError, OSError, struct.error, subprocess.SubprocessError) as error:
        if isinstance(error, subprocess.CalledProcessError):
            error = f"{error.cmd[0]} returned {error.returncode}, see probe.log"
        sys.exit(f"session_audio failed: {error}")
