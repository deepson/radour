#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Validate the pinned Windows VST in DAW Lab using a new isolated profile."""
import argparse
import importlib.util
import os
from pathlib import Path
import re
import subprocess
import tempfile

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("studio_runtime", Path(__file__).with_name("studio_runtime.py"))
studio_runtime = importlib.util.module_from_spec(spec)
spec.loader.exec_module(studio_runtime)
spec = importlib.util.spec_from_file_location("dawlab_runner", HERE / "runner.py")
runner = importlib.util.module_from_spec(spec)
spec.loader.exec_module(runner)
require = runner.require

# Keep scan, actual VST scanner, Lua and the reload in the same private
# mount namespace. No persistent WINEPREFIX, cache or access to user plugins.
BOOT = r"""
umask 077
ulimit -c 0
mkdir -p /tmp/.X11-unix /profile/test /empty
/xvfb :3 -screen 0 1280x720x24 -nolisten tcp -noreset >&2 &
for n in {1..100}; do test ! -S /tmp/.X11-unix/X3 || break; sleep .025; done
test -S /tmp/.X11-unix/X3
"$WINELOADER" wineboot.exe -i >&2
"$WINESERVER" -w
mkdir -p "$WINEPREFIX/drive_c/Program Files/VstPlugins"
cp /probe/fixture/Gain.dll "$WINEPREFIX/drive_c/Program Files/VstPlugins/Gain.dll"
lib=/studio/lib/ardour9
"$lib/dawlab-scan-windows" --prefix "$WINEPREFIX" --sync | tee /tmp/sync.json
"$lib/dawlab-scan-windows" --prefix "$WINEPREFIX" > /tmp/confirm.json
"$lib/dawlab-launch-windows" --prefix "$WINEPREFIX" --dry-run > /tmp/launch.json
/usr/bin/python3 -IB - <<'PY'
import json
from pathlib import Path
a, b = [json.loads(Path("/tmp/" + file + ".json").read_bytes()) for file in ("sync", "confirm")]
assert a["ok"] and a["plugins"] == 1 and a["activated"] and b["ok"] and not b["activated"]
assert all(a[k] == b[k] for k in ("profile", "plugins", "scan", "sha256", "prefix"))
c = json.loads(Path("/tmp/launch.json").read_bytes())
assert c["ok"] and c["dry_run"] and all(a[k] == c[k] for k in ("profile", "plugins", "scan", "sha256", "prefix"))
env = c["environment"]
assert env["DAWLAB_WINDOWS_DATA_HOME"] == "/profile/share" and env["XDG_DATA_HOME"] == "/profile/share"
assert env["DAWLAB_WINDOWS_VST2"] == a["scan"]["vst2"] and env["WINEPREFIX"] == a["prefix"]
assert env["WINELOADER"] == "/studio/runtime/wine/bin/wine" and env["WINESERVER"] == "/studio/runtime/wine/bin/wineserver"
print("DAWLAB_PROFILE_OK")
PY
profile=$(/usr/bin/python3 -IB -c 'import json;print(json.load(open("/tmp/sync.json"))["profile"])')
export LXVST_PATH="$profile/home/.vst/yabridge"
test -f "$LXVST_PATH/Gain.so"
test "$XDG_DATA_HOME" = /profile/share
export ARDOUR_DLL_PATH="$lib" ARDOUR_DATA_PATH=/studio/share/ardour9 ARDOUR_CONFIG_PATH=/studio/etc/ardour9
export DAWLAB_YABRIDGE_LIBDIR=/studio/runtime/yabridge
LD_LIBRARY_PATH="$lib" "$lib/ardour-vst-scanner" -v "$LXVST_PATH/Gain.so"
export DAWLAB_WINDOWS_VST2="$LXVST_PATH" LXVST_PATH=/empty
export DAWLAB_WINDOWS_DATA_HOME=/profile/share
for phase in create reopen; do
    /studio/bin/ardour9-lua -- /probe/session.lua "$phase"
done
"""

def validate(log):
    require(log.count("DAWLAB_PROFILE_OK") == 1, "profile verification failed")
    phases = re.findall(r"^DAWLAB_DONE\|(create|reopen)$", log, re.M)
    rows = re.findall(r"^DAWLAB_INSERT\|(create|reopen)\|(\d+)\|(\d+)\|([.\d]+)$", log, re.M)
    require(phases == ["create", "reopen"] and len(rows) == 2, "missing create/reopen")
    for row, phase in zip(rows, phases):
        require(row == (phase, rows[0][1], str(0x4c477031), "0.375"), "wrong insert or state")
    expected = {"library": "/studio/runtime/yabridge/libyabridge-vst2.so",
                "host": "/studio/runtime/yabridge/yabridge-host.exe",
                "plugin": "/profile/wine/drive_c/Program Files/VstPlugins/Gain.dll",
                "wine prefix": "/profile/wine <overridden>", "hosting mode": "individually, 64-bit"}
    instances = {}
    for ident, key, value in re.findall(r"^\d\d:\d\d:\d\d \[(Gain-[^\]]+)\] ([a-z ]+): +'([^'\n]*)'$", log, re.M):
        if key in expected:
            require(value == expected[key], "unexpected Windows plugin, prefix, library or host")
            instances.setdefault(ident, set()).add(key)
    require(sum(set(expected) == keys for keys in instances.values()) >= 2, "missing create/reopen hosts")
    return rows[0][1]


def probe(studio, xvfb, manifest_sha256, out, execute=False):
    studio = studio.resolve(strict=True)
    require(not out.resolve().is_relative_to(studio), "choose a log outside Studio")
    require(not out.exists(), "choose a new log")
    require(runner.sha(studio / "SHA256SUMS") == manifest_sha256, "unexpected manifest")
    subprocess.run(["/usr/bin/sha256sum", "--check", "--strict", "--quiet", "SHA256SUMS"],
                   cwd=studio, env={"PATH": "/usr/bin:/bin"}, check=True)
    with tempfile.TemporaryDirectory() as td:
        temp = Path(td)
        runner.stage(xvfb, temp / "Xvfb", runner.XVFB_SHA, 0o755)
        studio_runtime.runtime(studio, temp)
        runner.controls(temp, 128)
        (temp / "passwd").write_text(f"probe:x:{os.getuid()}:{os.getgid()}:Probe:/profile:/bin/false\n")
        (temp / "group").write_text(f"probe:x:{os.getgid()}:\n")
        (temp / "isolated.toml").write_text('["Gain.so"]\n')
        args = runner.sandbox(temp, "isolated", 128, 128)
        args = args[:args.index("--")]
        args += ["--ro-bind", str(studio), "/studio",
                 "--ro-bind", str(HERE / "session.lua"), "/probe/session.lua"]
        for family in ("lv2", "ladspa", "vst", "vst3", "lxvst", "clap"):
            system = Path("/usr/lib") / family
            if system.is_dir():
                args += ["--tmpfs", str(system)]
            args += ["--setenv", family.upper() + "_PATH", "/empty"]
        for key, value in {
            "PATH": "/studio/runtime/yabridge:/studio/runtime/wine/bin:/usr/bin:/bin",
            "WINELOADER": "/studio/runtime/wine/bin/wine",
            "WINESERVER": "/studio/runtime/wine/bin/wineserver", "LC_ALL": "C.UTF-8"
        }.items():
            args += ["--setenv", key, value]
        args += ["--", "/bin/bash", "-euo", "pipefail", "-c", BOOT]
        if not execute:
            print("Verified the package and Gain fixture. No Windows host launched.")
            return
        with out.open("xb") as log:
            result = subprocess.run(args, cwd=temp, env={"PATH": "/usr/bin:/bin", "LC_ALL": "C"},
                                    stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                                    stderr=subprocess.STDOUT, timeout=165)
            log.write(result.stdout)
            result.check_returncode()
        uid = validate(out.read_text(errors="replace"))
        print(f"PASS yabridge, Dummy 48 kHz, DAW Lab Windows insert {uid}, gain 0.375 after reload")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    cli.add_argument("--studio", type=Path, required=True)
    cli.add_argument("--xvfb", type=Path, required=True)
    cli.add_argument("--manifest-sha256", required=True)
    cli.add_argument("--out", type=Path, required=True)
    cli.add_argument("--execute", action="store_true")
    try:
        probe(**vars(cli.parse_args()))
    except (ValueError, KeyError, OSError, subprocess.SubprocessError) as error:
        raise SystemExit(f"session_probe failed: {error if not isinstance(error, subprocess.CalledProcessError) else error.returncode}")
