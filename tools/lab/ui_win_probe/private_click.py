#!/usr/bin/python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Run only the synthetic Win64 editor in an isolated Xvfb/Wine instance."""
import argparse
import importlib.util
import os
from pathlib import Path
import subprocess
import tempfile

HERE = Path(__file__).resolve().parent
WINE = HERE.parent / "wine_probe"
EXPECTED = "05cb0ec4408dbc3f258fb15b32b98e6414c5ec857dba05a83671134a1ec7e79d"


def load(path):
    spec = importlib.util.spec_from_file_location(path.stem, path)
    result = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(result)
    return result


runner = load(WINE / "runner.py")
require = runner.require


def command(temp, opening):
    args = runner.sandbox(temp, "isolated", 128, 128)
    require("--unshare-all" in args and "--clearenv" in args and "--bind" not in args,
            "changed bridge sandbox")
    cut = args.index("/runtime/yabridge")
    args = args[:cut+1]
    require(args[-3:] == ["--ro-bind", str(temp / "runtime/yabridge"), "/runtime/yabridge"], "bad mounts")
    args += ["--symlink", "/runtime/yabridge", "/profile/share/yabridge", "--chdir", "/probe"]
    for path, dest in [("fixture/xhost", "/probe/check"), ("fixture/ClickProbe.dll", "/probe/fixture/ClickProbe.dll"),
                       ("runtime/yabridge/libyabridge-chainloader-vst2.so", "/probe/wrappers/ClickProbe.so"),
                       ("config", "/probe/wrappers/yabridge.toml")]:
        args += ["--ro-bind", str(temp / path), dest]
    args += ["--symlink", "../fixture/ClickProbe.dll", "/probe/wrappers/ClickProbe.dll"]
    base = runner.sandbox(temp, "isolated", 128, 128)
    args += base[base.index("--setenv"):base.index("--")]
    boot, match, _ = runner.BOOT.partition("exec /usr/bin/python3")
    require(match and "-nolisten tcp" in boot and "wineboot.exe -i" in boot, "unexpected display setup")
    return args + ["--setenv", "LAB_OPEN", opening, "--setenv", "LAB_CLICK_XVFB", "private", "--", "/bin/bash", "-euc",
                   boot + "touch /profile/private-xvfb\nexec /probe/check"]


OPTIONS = {"default": "", "coordinates": "editor_coordinate_hack = true",
           "xembed": "editor_xembed = true",
           "both": "editor_coordinate_hack = true\neditor_xembed = true"}


# Upstream development build 5.1.1-72-g7529c2d6, 64-bit VST2 only.
# Do not mix host and native library from different builds.
FIX = {
    "libyabridge-vst2.so": "b4412de09e5c5838ac6172efeb1259cb0824d21a459e9017ea35568ba67d4bde",
    "libyabridge-chainloader-vst2.so": "b4533abe7eb6a1699fec7d3bb8343c8a7c72f6da23f6305b03fde33dbe7e41bf",
    "yabridge-host.exe": "c5a217656e2b1f7410135e3578a5b4c1992ed7f0adea9210cedef359f4fd1c26",
    "yabridge-host.exe.so": "bc77ce66e45c9b4786b6761efd703cd044509ee23b94eaad8607e3841ef451e5",
}


def run(studio, xvfb, log, execute=False, editor="default", upstream=None, opening="away"):
    require(not log.exists() and not log.resolve().is_relative_to(studio.resolve()), "choose a new log")
    with tempfile.TemporaryDirectory() as work:
        temp = Path(work)
        runner.stage(xvfb, temp / "Xvfb", runner.XVFB_SHA, 0o755)
        load(WINE / "studio_runtime.py").runtime(studio.resolve(strict=True), temp)
        require(runner.sha(HERE / "xhost.c") == "ed45c897f37aee8c95e35aa32aabd5113f3084055ae526d61b72147c80d05128",
                "review native test program")
        load(HERE / "build.py").build(temp / "fixture")
        require(runner.sha(temp / "fixture/ClickProbe.dll") == EXPECTED, "unexpected DLL")
        (temp / "passwd").write_text(f"probe:x:{os.getuid()}:{os.getgid()}:Probe:/profile:/bin/false\n")
        (temp / "group").write_text(f"probe:x:{os.getgid()}:\n")
        (temp / "config").write_text('["ClickProbe.so"]\n' + OPTIONS[editor] + "\n")
        if upstream:
            folder = temp / "runtime/yabridge"
            folder.rename(temp / "factory")
            for name, digest in FIX.items():
                runner.stage(upstream / name, folder / name, digest, 0o755)
        args = command(temp, opening)
        if not execute:
            print("Verified runtime, local editor and test logic. Windows host not started.")
            return
        proc = subprocess.run(args, cwd=temp, env={"PATH": "/usr/bin:/bin", "LC_ALL": "C"},
                              stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                              stderr=subprocess.STDOUT, timeout=120)
        with log.open("xb") as target:
            target.write(proc.stdout)
        text = proc.stdout.decode(errors="replace")
        for line in text.splitlines():
            if line.startswith(("FAIL", "PASS", "size=")) or " parent=" in line:
                print(line)
        require("'/probe/fixture/ClickProbe.dll'" in text and "'individually, 64-bit'" in text,
                "unexpected Wine host or fixture")
        if upstream:
            require("Initializing yabridge version 5.1.1-72-g7529c2d6" in text, "unexpected host version")
        require(proc.returncode == 0 and text.count("PASS private XTest:") == 1, "editor check failed")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    for name in ("studio", "xvfb", "log"):
        cli.add_argument("--"+name, type=Path, required=True)
    cli.add_argument("--execute", action="store_true")
    cli.add_argument("--editor", choices=tuple(OPTIONS), default="default")
    cli.add_argument("--upstream", type=Path, help="directory with the pinned 7529c2d6 VST2 binaries")
    cli.add_argument("--opening", choices=("away", "origin", "notify", "move"), default="away")
    run(**vars(cli.parse_args()))
