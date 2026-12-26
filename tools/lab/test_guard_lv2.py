#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Check installed DAW Lab LV2 guard and missing-insert recovery in private Dummy sessions."""
import argparse
import base64
import os
from pathlib import Path
import subprocess
import tempfile
import uuid
import xml.etree.ElementTree as ET

URI = "urn:ardour:a-comp"
THRESHOLD = -23.5
LUA = r'''
local source, target, phase, ident = arg[1], arg[2], arg[3], arg[4]
local uri, threshold = arg[5], tonumber(arg[6])
local lv2 = ARDOUR.PluginType.LV2
local api = ARDOUR.LuaAPI
assert(load_session("/test/Guard", source), "cannot open " .. source)
assert(not api.new_plugin_info(uri, lv2):isnil(), "ACE Compressor not discoverable")

if phase == "direct" then
  assert(api.new_plugin(Session, uri, lv2, ""):isnil(), "load ignored Bridge")
  assert(not api.new_plugin(Session, "urn:ardour:a-eq", lv2, ""):isnil(), "other LV2 was blocked")
else
  local t
  if phase == "create" then
    t = Session:new_audio_track(1, 2, ARDOUR.RouteGroup(), 1, "GuardTrack",
      ARDOUR.PresentationInfo.max_order, ARDOUR.TrackMode.Normal, true):front()
    local p = api.new_plugin(Session, uri, lv2, "")
    assert(not p:isnil(), "cannot instantiate compressor")
    t:add_processor_by_index(p, 0, nil, true)
    assert(api.set_processor_param(p, 4, threshold), "cannot set Threshold")
    ident = p:to_stateful():id():to_s()
  else
    t = Session:route_by_name("GuardTrack")
  end
  assert(not t:isnil(), "missing track")
  local found, unknown, n = 0, 0, 0
  while true do
    local p = t:nth_processor(n)
    if p:isnil() then break end
    n = n + 1
    local missing = not p:to_unknownprocessor():isnil()
    if missing then unknown = unknown + 1 end
    -- UnknownProcessor owns a fresh transient ID. Its saved XML carries the
    -- original insert's ID, checked independently below after each save.
    if (phase == "blocked" and missing) or
       (phase ~= "blocked" and p:to_stateful():id():to_s() == ident) then
      found = found + 1
      if phase == "blocked" then
        assert(p:to_plugininsert():isnil() and p:name():find("ACE Compressor", 1, true),
               "expected UnknownProcessor for compressor")
      else
        local insert = p:to_plugininsert()
        assert(not missing and not insert:isnil() and insert:enabled(), "expected active PluginInsert")
        assert(insert:plugin(0):unique_id() == uri, "wrong LV2 ID")
        local value = api.get_processor_param(p, 4, true)
        assert(value == threshold, "wrong Threshold " .. tostring(value))
      end
    end
  end
  assert(found == 1 and unknown == (phase == "blocked" and 1 or 0),
         "processor identity or unknown count mismatch")
  assert(Session:save_state(target) == 0, "cannot save " .. target)
end
close_session()
print("GUARD_OK " .. phase .. " " .. target)
'''


def policy():
    encoded = base64.b64encode(URI.encode()).decode()
    return f"""[Policy]
version=1
generation={uuid.uuid4()}

[Defaults]
host=Auto
wine=
prefix=
dxvk=false
vkd3d=false

[Plugin LV2 {encoded}]
host=Bridge
"""


def check(studio):
    if Path(__file__) != Path("/guard.py") or Path.cwd() != Path("/test") or os.getenv("HOME") != "/test/home":
        raise RuntimeError("Run via the isolated launcher")
    session = Path("/test/Guard")
    ini = Path("/test/config/dawlab9/plugin-hosts.ini")
    lua = Path("/test/guard.lua")
    lua.write_text(LUA)

    def invoke(label, tool, *args):
        p = subprocess.run([studio / "bin" / tool, *args], stdout=subprocess.PIPE,
                           stderr=subprocess.STDOUT, timeout=30, encoding="utf-8", errors="replace")
        Path(f"/test/{label}.log").write_text(p.stdout)
        if p.returncode or "has no trash collector" in p.stdout:
            raise RuntimeError(f"{tool} exited {p.returncode}\n{p.stdout}")
        return p.stdout

    def phase(source, target, mode, ident="", original=None):
        log = invoke(target, "ardour9-lua", "--", lua, source, target, mode, ident, URI, str(THRESHOLD))
        denied = f"DAW Lab [BridgeUnavailable] LV2 {URI}" in log
        if f"GUARD_OK {mode} {target}" not in log or denied != (mode in ("blocked", "direct")):
            raise RuntimeError(f"{mode} {source} -> {target}\n{log}")
        if mode == "direct":
            print("PASS  direct refusal, unrelated ACE EQ still loads", flush=True)
            return
        tree = ET.parse(session / f"{target}.ardour")
        route = tree.find('Routes/Route[@name="GuardTrack"]')
        items = route.findall(f'Processor[@unique-id="{URI}"]') if route is not None else []
        if len(items) != 1 or (ident and items[0].get("id") != ident):
            raise AssertionError(f"{target}: missing or duplicate {URI}")
        proc = items[0]
        threshold = proc.find('.//Port[@symbol="thr"]')
        if threshold is None or float(threshold.get("value")) != THRESHOLD:
            raise AssertionError(ET.tostring(proc, encoding="unicode")[:2400])
        xml = ET.canonicalize(ET.tostring(proc), strip_text=True)
        if original is not None and xml != original:
            raise AssertionError(f"{target}: saved compressor XML changed")
        print(f"PASS  {target} {mode}, id={proc.get('id')} threshold={THRESHOLD}", flush=True)
        return proc.attrib["id"], xml

    invoke("Guard", "dawlab9-new_session", "-m", "2", "-s", "48000", session)
    ident, original = phase("Guard", "Native", "create")
    ini.parent.mkdir(parents=True, exist_ok=True)
    ini.write_text(policy(), encoding="utf-8")
    phase("Guard", "Refusal", "direct")
    phase("Native", "Blocked", "blocked", ident, original)
    phase("Blocked", "BlockedAgain", "blocked", ident, original)
    ini.unlink()
    phase("BlockedAgain", "Recovered", "recovered", ident, original)


def isolated(studio, work):
    lib = studio / "lib/ardour9"
    cmd = ["bwrap", "--die-with-parent", "--unshare-net", "--unshare-pid", "--new-session",
           "--clearenv", "--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp", "--tmpfs", "/run"]
    for folder in ("/usr", "/etc", "/bin", "/lib", "/lib64"):
        if Path(folder).exists():
            cmd += ["--ro-bind", folder, folder]
    for part in ("bin", "lib", "share", "etc"):
        cmd += ["--ro-bind", studio / part, studio / part]
    cmd += ["--tmpfs", lib / "backends", "--tmpfs", lib / "LV2"]
    for item in ("backends/libdummy_audiobackend.so", "LV2/a-comp.lv2", "LV2/a-eq.lv2", "LV2/reasonablesynth.lv2"):
        cmd += ["--ro-bind", lib / item, lib / item]
    cmd += ["--bind", work, "/test", "--chdir", "/test", "--ro-bind", Path(__file__).resolve(), "/guard.py"]
    env = {"HOME": "home", "XDG_CONFIG_HOME": "config", "XDG_CACHE_HOME": "cache",
           "XDG_DATA_HOME": "data", "XDG_STATE_HOME": "state", "XDG_RUNTIME_DIR": "runtime"}
    for key, name in env.items():
        (work / name).mkdir(mode=0o700)
        cmd += ["--setenv", key, "/test/" + name]
    (work / "empty").mkdir()
    for key in ("LV2_PATH", "LADSPA_PATH", "LXVST_PATH", "VST_PATH", "VST3_PATH"):
        cmd += ["--setenv", key, "/test/empty"]
    cmd += ["--setenv", "PATH", "/usr/bin:/bin", "--setenv", "LC_ALL", "C.UTF-8",
            "--setenv", "ARDOUR_BACKEND_PATH", lib / "backends",
            "python3", "-B", "/guard.py", "--inside", studio]
    result = subprocess.run(cmd, timeout=180)
    if result.returncode:
        raise SystemExit(result.returncode)


if __name__ == "__main__":
    root = Path(__file__).resolve().parents[2] if __file__ != "/guard.py" else Path("/")
    default = root / "local/Studio" if (root / "local/Studio/start.sh").is_file() else root.parent / "Studio"
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--inside", action="store_true", help=argparse.SUPPRESS)
    parser.add_argument("--keep", type=Path, help="New directory for synthetic XML and logs")
    parser.add_argument("studio", type=Path, nargs="?", default=default)
    args = parser.parse_args()
    if args.inside:
        check(args.studio)
    elif args.keep:
        args.keep.mkdir(mode=0o700)
        isolated(args.studio.resolve(), args.keep.resolve())
    else:
        with tempfile.TemporaryDirectory(prefix="guard-lv2-") as work:
            isolated(args.studio.resolve(), Path(work))
