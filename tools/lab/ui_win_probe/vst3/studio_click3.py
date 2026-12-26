#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Check Studio 62/63/64 and build ClickProbe3. Only --execute starts private Xvfb/Win64."""
import argparse
import importlib.util
from pathlib import Path
import re
import sys

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
import studio_click as base
from studio_click import require, runner

spec = importlib.util.spec_from_file_location("build3", HERE / "build.py")
fixture = importlib.util.module_from_spec(spec)
spec.loader.exec_module(fixture)

MANIFESTS = {
    "c49f47e18f51c47c23e41665b3cf0383825939f98007674e24181131747189e0": 64,
    "089acc3d25c7c68e8f041c435b4a73bd66c470bf86873be4c4cb01d877fa5f76": 62,
    "e4f9d5b77045ee6f8b77c928fb7c96d7f45dc6ecd7cb796cf9969ae396e289c1": 63,
}
EXPECTED = "59bada6ea9fe4fca9badae30acbc7d8bf3811cff2123272867ebab6b95efe6dc"
BOOT = base.COMMON_BOOT + r"""
export VST3_PATH=/probe/wrappers DAWLAB_WINDOWS_VST3=/probe/wrappers
LD_LIBRARY_PATH="$lib" "$lib/ardour-vst3-scanner" -v /probe/wrappers/ClickProbe3.vst3
exec /usr/bin/python3 -IB /probe/window3.py
"""


def command(temp, studio, external_resize=False):
    contents = "/probe/wrappers/ClickProbe3.vst3/Contents/"
    boot = BOOT.rstrip() + (" --external-resize" if external_resize else "")
    return base.private_command(temp, studio, boot, (
        (HERE.parent / "studio_window.py", "/probe/studio_window.py"),
        (HERE / "window3.py", "/probe/window3.py"),
        (temp / "fixture", "/probe/fixture"),
        (temp / "runtime/yabridge/libyabridge-chainloader-vst3.so", contents + "x86_64-linux/ClickProbe3.so"),
        (temp / "config", "/probe/wrappers/yabridge.toml")),
        ("/probe/fixture/ClickProbe3.vst3", contents + "x86_64-win/ClickProbe3.vst3"))


def validate(text, external_resize=False):
    method = "XResizeWindow" if external_resize else "button"
    ids = re.findall(r"^LUA ClickProbe3 (create|verify) ([0-9]+) ([.0-9]+)$", text, re.M)
    require(len(ids) == 2 and ids[0][0] == "create" and ids[1][0] == "verify" and ids[0][1] == ids[1][1]
            and float(ids[0][2]) == 1 and float(ids[1][2]) == .75, "Lua state or processor ID mismatch")
    key = re.findall(rf"^GTK START first (P-\d+-{ids[0][1]})$", text, re.M)
    require(len(key) == 1 and "failed to load chunk-data" not in text, "missing key or VST3 state error")
    tail = text
    for phase, bars in (("first", {"360": "272", "383": "290"}), ("reopen", {"360": "204", "383": "218"})):
        start, end = "GTK START " + phase + " " + key[0], "GTK DONE " + phase
        require(text.count(start) == text.count(end) == 1 and start in tail, "missing GTK phase")
        part, done, tail = tail.partition(start)[2].partition(end)
        frames = re.findall(rf"^GTK READY {phase} bar=(\d+) width=(\d+) ", part, re.M)
        require(done and len(frames) == 1 and bars.get(frames[0][1]) == frames[0][0] and
                f"GTK STATE {phase} {key[0]} Port=0.75 Comp=0.75 Cont=0.75" in part,
                "missing GTK or saved VST3 evidence")
        for field in ("'/probe/fixture/ClickProbe3.vst3'", "'individually, 64-bit'",
                      "'/studio/runtime/yabridge/libyabridge-vst3.so'",
                      "'/studio/runtime/yabridge/yabridge-host.exe'", "5.1.1-72-g7529c2d6"):
            require(field in part, "missing bridge evidence: " + field)
        if phase == "first":
            clicks = re.findall(r"^CLICK window=(\d+,\d+) editor=\d+,\d+ width=(\d+) sent=(\d+,\d+) "
                                r"received=(\d+,\d+) delta=0,0 bar=(\d+)$", part, re.M)
            w = frames[0][1]
            end_width = clicks[-1][1] if clicks else ""
            require(end_width == w, "editor did not return to its initial size")
            resized = re.findall(r"^RESIZE method=(\w+) from=(\d+) to=(\d+) bar=(\d+)$", part, re.M)
            require(resized == [(method, w, "540", "204"), (method, "540", w, "204" if w == "360" else "218")]
                    and part.count("XResizeWindow GTK=") == (2 if external_resize else 0),
                    "wrong resize method or missing size feedback")
            expected = [(w, "74,64", "68" if w == "360" else "73")] * 2 + [
                (w, "286,64", "136" if w == "360" else "145"), ("540", "429,228", "408"),
                ("540", "111,228", "306"), (end_width, "74,152", "204" if end_width == "360" else "218")]
            require(part.count("CLICK window=") == 6 and
                    [(w, pt, b) for _, w, pt, got, b in clicks if pt == got] == expected and
                    clicks[0] == clicks[1] and clicks[1][0] != clicks[2][0] and clicks[3][0] != clicks[4][0]
                    and f"PASS private VST3 movement, {method}, exact clicks and gain" in part,
                    "incomplete GTK input")
    require("PASS Studio ClickProbe3" in tail and "LUA ClickProbe3 verify" in tail, "missing completion")


def run(studio, xvfb, log, execute=False, external_resize=False):
    manifest = runner.sha(studio / "SHA256SUMS")
    require(manifest in MANIFESTS, "unexpected manifest")
    with base.prepared(studio, xvfb, manifest, log) as (studio, temp, env, development):
        require(development, "unreviewed bridge")
        fixture.build(temp / "fixture", observer=True)
        require(runner.sha(temp / "fixture/ClickProbe3.vst3") == EXPECTED, "unexpected PE")
        (temp / "config").write_text('["ClickProbe3.vst3"]\n')
        args = command(temp, studio, external_resize)
        if not execute:
            print(f"PASS Studio {MANIFESTS[manifest]}, runtime, Xvfb, ClickProbe3, native and pixel checks. No hosts started.")
            return
        code, text = base.capture(args, temp, env, log)
        for line in text.splitlines():
            if line.startswith(("LUA ClickProbe3", "GTK ", "CLICK ", "REQUEST ", "RESIZE ", "PIXELS ", "XResizeWindow ", "PASS ")):
                print(line)
        require(code == 0, f"private run failed ({code}), see {log}")
        validate(text, external_resize)
        print("PASS independent bridge and VST3 session evidence")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    for name in ("studio", "xvfb", "log"):
        cli.add_argument("--" + name, type=Path, required=True)
    cli.add_argument("--execute", action="store_true")
    cli.add_argument("--external-resize", action="store_true",
                     help="test GTK parent resizing through X11 instead of the plugin button")
    run(**vars(cli.parse_args()))
