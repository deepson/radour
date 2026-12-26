#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Only --execute invokes the existing Studio sandbox with a pinned private executable."""
import argparse
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import studio_click3 as probe
from studio_click3 import runner, require

STUDIO63 = "e4f9d5b77045ee6f8b77c928fb7c96d7f45dc6ecd7cb796cf9969ae396e289c1"
BINARIES = {
    "control": "77931dd29d46e8e06fe2a8c051cfea60546fadd4d27ce86812c9f76beff96ad6",
    "gtk": "5db9347a81bb411561ea62dca2b780c410cf01d58e4cba9d4f4a4f9d9f319ebc",
}


def command(temp, studio, external_resize):
    args = probe.command(temp, studio, external_resize)
    split = args.index("--")
    return args[:split] + ["--ro-bind", str(temp / "app"),
                          "/studio/lib/ardour9/ardour-9.8.10"] + args[split:]


def run(studio, private, variant, xvfb, log, external_resize=False, execute=False):
    private = private.resolve(strict=True)
    require(not log.resolve().is_relative_to(private), "choose a log outside the private build")
    with probe.base.prepared(studio, xvfb, STUDIO63, log) as (studio, temp, env, development):
        require(development, "unreviewed bridge")
        runner.stage(private / variant, temp / "app", BINARIES[variant], 0o755)
        probe.fixture.build(temp / "fixture", observer=True)
        require(runner.sha(temp / "fixture/ClickProbe3.vst3") == probe.EXPECTED, "unexpected PE")
        (temp / "config").write_text('["ClickProbe3.vst3"]\n')
        args = command(temp, studio, external_resize)
        print(f"Private {variant} {BINARIES[variant]}", flush=True)
        if not execute:
            print("PASS private Studio 63 preparation only, no hosts started")
            return
        code, text = probe.base.capture(args, temp, env, log)
        for line in text.splitlines():
            if line.startswith(("LAB_RESIZE ", "GTK ", "CLICK ", "REQUEST ", "RESIZE ", "PIXELS ",
                                "XResizeWindow ", "LUA ClickProbe3 ", "PASS ")):
                print(line)
        require(code == 0, f"private run failed ({code}), see {log}")
        probe.validate(text, external_resize)
        if not external_resize:
            require("LAB_RESIZE request=540x324" in text, "missing VST3 request")
            require("LAB_RESIZE plan=540x358" in text, "missing GTK size decision")
            require(("LAB_RESIZE gdk=540x358" in text) == (variant == "control"), "wrong resize path")
        print("PASS private resize, all clicks, VST3 streams, session and independent Lua readback")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    for name in ("studio", "private", "xvfb", "log"):
        cli.add_argument("--" + name, type=Path, required=True)
    cli.add_argument("--variant", choices=BINARIES, required=True)
    cli.add_argument("--execute", action="store_true")
    cli.add_argument("--external-resize", action="store_true")
    run(**vars(cli.parse_args()))
