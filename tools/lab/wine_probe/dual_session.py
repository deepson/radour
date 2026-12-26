#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Opt-in disposable Studio probe. Two known VST2 IDs and one Wine runtime."""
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
spec = importlib.util.spec_from_file_location("dual_runner", HERE / "runner.py")
runner = importlib.util.module_from_spec(spec)
spec.loader.exec_module(runner)
require = runner.require
ALT_SHA = "656f8d01f6defc90ec5a2cb8a4b04af7bd671160ac6ec9235ee5f48fd3052f60"

BOOT = r"""
umask 077
ulimit -c 0
mkdir -p /tmp/.X11-unix /profile/test /profile/dual /empty
/xvfb :3 -screen 0 1280x720x24 -nolisten tcp -noreset >&2 &
for n in {1..100}; do test ! -S /tmp/.X11-unix/X3 || break; sleep .025; done
test -S /tmp/.X11-unix/X3
unset WINEPREFIX
lib=/studio/lib/ardour9
export ARDOUR_DLL_PATH="$lib" ARDOUR_DATA_PATH=/studio/share/ardour9 ARDOUR_CONFIG_PATH=/studio/etc/ardour9
export DAWLAB_YABRIDGE_LIBDIR=/studio/runtime/yabridge
export DAWLAB_WINDOWS_DATA_HOME=/profile/share
test "$(readlink -f "$XDG_DATA_HOME/yabridge")" = "$DAWLAB_YABRIDGE_LIBDIR"
for name in Gain Alternate; do
    prefix="/profile/pfx-$name"
    test ! -e "$prefix"
    WINEPREFIX="$prefix" "$WINELOADER" wineboot.exe -i >&2
    WINEPREFIX="$prefix" "$WINESERVER" -w
    test -f "$prefix/system.reg" && test -d "$prefix/dosdevices" || exit 1
    dest="$prefix/drive_c/Program Files/VstPlugins"
    mkdir -p "$dest"
    cp "/probe/fixture/$name.dll" "$dest/$name.dll"
    if [[ -n ${LAB_PAIRED_TEST:-} ]]; then
        "$lib/dawlab-scan-windows" --prefix "$prefix" --sync | tee "/tmp/$name.json"
        folder=$(/usr/bin/python3 -IB -c 'import json,sys; print(json.load(open(sys.argv[1]))["scan"]["vst2"])' "/tmp/$name.json")
        test "$(readlink -f "$folder/$name.dll")" = "$dest/$name.dll"
        WINEPREFIX="$prefix" LD_LIBRARY_PATH="$lib" "$lib/ardour-vst-scanner" -v "$folder/$name.so"
        continue
    fi
    cp "$DAWLAB_YABRIDGE_LIBDIR/libyabridge-chainloader-vst2.so" "/profile/dual/$name.so"
    ln -s "$dest/$name.dll" "/profile/dual/$name.dll"
    test "$(realpath "/profile/dual/$name.dll")" = "$dest/$name.dll"
    test ! -e "$dest/dosdevices"
done
if [[ -n ${LAB_PAIRED_TEST:-} ]]; then
    unset DAWLAB_WINDOWS_DATA_HOME DAWLAB_YABRIDGE_LIBDIR
    pair=("$lib/dawlab-pair-windows" --prefix /profile/pfx-Gain --prefix /profile/pfx-Alternate)
    "${pair[@]}" | tee /tmp/pair.json
    digest=$(/usr/bin/python3 -IB -c 'import json; d=json.load(open("/tmp/pair.json")); assert d["ok"] and d["dry_run"] and [p["modules"][0]["ids"] for p in d["profiles"]]==[[0x4c477031],[0x4c477032]]; print(d["sha256"])')
    for phase in create reopen; do
        echo "DUAL_START|$phase"
        LAB_DUAL_PHASE="$phase" "${pair[@]}" --launch --confirm-sha256 "$digest"
        echo "DUAL_END|$phase"
    done
    exit 0
fi
export LXVST_PATH=/profile/dual
for name in Gain Alternate; do
    LD_LIBRARY_PATH="$lib" "$lib/ardour-vst-scanner" -v "$LXVST_PATH/$name.so"
done
export DAWLAB_WINDOWS_VST2=/profile/dual LXVST_PATH=/empty
for phase in create reopen; do
    echo "DUAL_START|$phase"
    /studio/bin/ardour9-lua -- /probe/dual.lua "$phase"
    echo "DUAL_END|$phase"
done
"""

RECEIVER = r"""#!/bin/bash
set -euo pipefail
test -z "${WINEPREFIX+x}"
test "$ARDOUR_SELF" = /studio/start.sh
test "$DAWLAB_WINDOWS_VST2" != "$DAWLAB_WINDOWS_VST2_SECOND"
test "$DAWLAB_WINDOWS_DATA_HOME" = /profile/share
test -f "$DAWLAB_WINDOWS_VST2/Gain.so"
test -f "$DAWLAB_WINDOWS_VST2_SECOND/Alternate.so"
[[ "$LXVST_PATH" != *"$DAWLAB_WINDOWS_VST2_SECOND"* ]]
echo "DUAL_PAIRED|$LAB_DUAL_PHASE"
exec /studio/lib/ardour9/luasession -- /probe/dual.lua "$LAB_DUAL_PHASE"
"""

LUA = r"""
local phase = arg[1]
local root = "/profile/test/Dual"
assert(os.getenv("LAB_PROBE") == "sandbox" and not os.getenv("WINEPREFIX"))
assert(os.getenv("WINELOADER") == "/studio/runtime/wine/bin/wine")
assert(os.getenv("WINESERVER") == "/studio/runtime/wine/bin/wineserver")
if phase == "create" then
    assert(create_session(root, "Dual", 48000))
else
    assert(phase == "reopen" and load_session(root, "Dual"))
end
assert(AudioEngine:running() and AudioEngine:current_backend_name() == "Dummy")
assert(Session:sample_rate() == 48000)
local maps = {["/studio/runtime/yabridge/libyabridge-vst2.so"] = false}
local entries = {{"Gain", tostring(0x4c477031), 0.375}, {"Alternate", tostring(0x4c477032), 0.625}}
for _, entry in ipairs(entries) do
    local name, id, gain = entry[1], entry[2], entry[3]
    local dir = "/profile/dual"
    if os.getenv("LAB_PAIRED_TEST") then
        dir = os.getenv(name == "Gain" and "DAWLAB_WINDOWS_VST2" or "DAWLAB_WINDOWS_VST2_SECOND")
    end
    maps[dir .. "/" .. name .. ".so"] = false
    if phase == "create" then
        local route = Session:new_audio_track(2, 2, ARDOUR.RouteGroup(), 1, name,
            ARDOUR.PresentationInfo.max_order, ARDOUR.TrackMode.Normal, true):front()
        local insert = ARDOUR.LuaAPI.new_plugin(Session, id, ARDOUR.PluginType.LXVST, "")
        assert(not insert:isnil() and route:add_processor_by_index(insert, 0, nil, true) == 0)
        assert(ARDOUR.LuaAPI.set_processor_param(route:nth_plugin(0), 0, gain))
    end
end
if phase == "create" then assert(Session:save_state("") == 0) end
for _, entry in ipairs(entries) do
    local name, id, gain = entry[1], entry[2], entry[3]
    local route = Session:route_by_name(name)
    assert(not route:isnil() and route:nth_plugin(1):isnil())
    local fx = route:nth_plugin(0)
    assert(not fx:isnil() and fx:to_plugininsert():enabled())
    local plugin = fx:to_plugininsert():plugin(0)
    assert(plugin:unique_id() == id and plugin:get_parameter(0) == gain)
    print("DUAL_INSERT|" .. name .. "|" .. fx:to_stateful():id():to_s())
end
for line in io.lines("/proc/self/maps") do
    local name = line:match(" r%-xp .-(/.*)$")
    if name and maps[name] ~= nil then maps[name] = true end
end
for file, seen in pairs(maps) do assert(seen, "not mapped: " .. file) end
assert(not os.getenv("WINEPREFIX"))
collectgarbage()
close_session()
print("DUAL_OK|" .. phase)
"""

def alternate(temp, build):
    # Derive only from the staged, hash-checked fixture and header.
    src = temp / "tree/tools/lab/wine_probe/gain.c"
    text = src.read_text()
    for old, new in (("'p', '1'", "'p', '2'"), ("Lab Gain Probe", "Lab Alternate Probe")):
        require(text.count(old) == 1, "unexpected Gain source")
        text = text.replace(old, new)
    (temp / "alternate.c").write_text(text)
    subprocess.run(["/usr/bin/x86_64-w64-mingw32-gcc", "-std=c11", "-O2", "-fno-fast-math",
                    "-Wall", "-Wextra", "-Werror", "-I", temp / "tree/libs/ardour",
                    "-shared", "alternate.c", "-ffreestanding", "-nostdlib",
                    "-Wl,--entry,0,--no-insert-timestamp", "-o", "Alternate.dll"],
                   env={"PATH": "/usr/bin", "HOME": str(temp), "TMPDIR": str(temp)},
                   cwd=temp, check=True, timeout=60)
    require(build.inspect_dll(temp / "Alternate.dll", 64)["sha256"] == ALT_SHA, "unknown Alternate.dll")


def validate(log):
    phases = re.findall(r"^DUAL_START\|(\w+)\n(.*?)^DUAL_END\|\1$", log, re.M | re.S)
    require([p for p, _ in phases] == ["create", "reopen"], "missing phase")
    previous = None
    for phase, body in phases:
        require(body.splitlines().count("DUAL_OK|" + phase) == 1, "Lua did not confirm both mappings and close")
        inserts = re.findall(r"^DUAL_INSERT\|(\w+)\|(\d+)$", body, re.M)
        require([name for name, _ in inserts] == ["Gain", "Alternate"] and
                inserts[0][1] != inserts[1][1], "missing or repeated insert")
        require(previous is None or inserts == previous, "insert ID changed on reload")
        previous = inserts
        for name, _ in inserts:
            prefix = "/profile/pfx-" + name
            expected = {"wine prefix": prefix, "plugin": prefix + "/drive_c/Program Files/VstPlugins/" + name + ".dll",
                        "library": "/studio/runtime/yabridge/libyabridge-vst2.so",
                        "host": "/studio/runtime/yabridge/yabridge-host.exe",
                        "hosting mode": "individually, 64-bit", "plugin type": "VST2"}
            hosts = {}
            pattern = r"^\d\d:\d\d:\d\d \[(" + name + r"-[^\]]+)\] ([a-z ]+): +'([^'\n]*)'$"
            for ident, key, value in re.findall(pattern, body, re.M):
                if key in expected:
                    require(value == expected[key], f"{phase}: {ident}: unexpected {key}")
                    hosts.setdefault(ident, set()).add(key)
            require(len(hosts) == 1 and next(iter(hosts.values())) == set(expected),
                    f"{phase}: {name}: missing or duplicate bridge evidence")


def probe(studio, xvfb, manifest_sha256, out, execute=False, paired=False):
    studio = studio.resolve(strict=True)
    require(not out.resolve().is_relative_to(studio) and not out.exists(), "choose a fresh external log")
    require(runner.sha(studio / "SHA256SUMS") == manifest_sha256, "unexpected manifest")
    subprocess.run(["/usr/bin/sha256sum", "--check", "--strict", "--quiet", "SHA256SUMS"],
                   cwd=studio, env={"PATH": "/usr/bin:/bin"}, check=True)
    with tempfile.TemporaryDirectory() as td:
        temp = Path(td)
        runner.stage(xvfb, temp / "Xvfb", runner.XVFB_SHA, 0o755)
        studio_runtime.runtime(studio, temp)
        build, _ = runner.controls(temp, 128)
        alternate(temp, build)
        (temp / "passwd").write_text(f"probe:x:{os.getuid()}:{os.getgid()}:Probe:/profile:/bin/false\n")
        (temp / "group").write_text(f"probe:x:{os.getgid()}:\n")
        (temp / "isolated.toml").write_text('["Gain.so"]\n')
        (temp / "dual.lua").write_text(LUA)
        args = runner.sandbox(temp, "isolated", 128, 128)
        args = args[:args.index("--")]
        i = args.index("/profile/share/yabridge")
        require(args[i-2:i] == ["--symlink", "/runtime/yabridge"], "unexpected runner layout")
        args[i-1] = "/studio/runtime/yabridge"
        args += ["--ro-bind", str(studio), "/studio",
                 "--ro-bind", str(temp / "dual.lua"), "/probe/dual.lua",
                 "--ro-bind", str(temp / "Alternate.dll"), "/probe/fixture/Alternate.dll"]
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
        if paired:
            # Exercise the installed helpers and start.sh. Substitute only
            # the last GUI exec with a process checking delivered arguments.
            gui, = [f for f in (studio / "lib/ardour9").glob("ardour-[0-9]*") if f.is_file() and not f.is_symlink()]
            receiver = temp / "receiver"
            receiver.write_text(RECEIVER)
            receiver.chmod(0o755)
            args += ["--ro-bind", str(receiver), "/studio/lib/ardour9/" + gui.name,
                     "--setenv", "LAB_PAIRED_TEST", "1"]
        args += ["--", "/bin/bash", "-euo", "pipefail", "-c", BOOT]
        if not execute:
            print("Verified both test DLLs. No Windows host launched.")
            return
        with out.open("xb") as log:
            result = subprocess.run(args, cwd=temp, env={"PATH": "/usr/bin:/bin", "LC_ALL": "C"},
                                    stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                                    stderr=subprocess.STDOUT, timeout=240)
            # The bridge opens /dev/stderr separately. With a regular file it
            # can overwrite scanner output or markers at its own file offset.
            # A single pipe keeps the shell and both bridge streams ordered.
            log.write(result.stdout)
            result.check_returncode()
        transcript = out.read_text(errors="replace")
        validate(transcript)
        if paired:
            require(re.findall(r"^DUAL_PAIRED\|(\w+)$", transcript, re.M) == ["create", "reopen"],
                    "paired launcher was not exercised on both runs")
        print("PASS dual prefixes, two inserts in one DAW, Dummy 48 kHz, create and reopen")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    cli.add_argument("--studio", type=Path, required=True)
    cli.add_argument("--xvfb", type=Path, required=True)
    cli.add_argument("--manifest-sha256", required=True)
    cli.add_argument("--out", type=Path, required=True)
    cli.add_argument("--execute", action="store_true")
    cli.add_argument("--paired", action="store_true", help="use installed scan, pair and startup helpers")
    probe(**vars(cli.parse_args()))
