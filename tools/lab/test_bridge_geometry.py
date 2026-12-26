#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-2.0-or-later
"""Verify YTK X11 editor positioning on private Xvfb without any audio or plugin."""
import argparse
import os
from pathlib import Path
import shlex
import shutil
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from test_plugin_dialog import flags


def test(build, tmp):
    libraries = ("ytkmm", "ydkmm", "ytk", "ydk", "ydk-pixbuf", "ztkmm", "ztk")
    modules = [build / "libs/tk" / name / f"lib{name}.so" for name in libraries]
    libs = shlex.split(subprocess.check_output(
        ["pkg-config", "--libs", "pangomm-1.4", "giomm-2.4", "x11"], text=True))
    exe = tmp / "probe"
    subprocess.run([*flags(build, Path("libs/ardour")), "-Ilibs/tk/ydk/x11",
                    HERE / "test_bridge_geometry.cc", *modules, *libs, "-o", exe],
                   env={"HOME": str(tmp), "TMPDIR": str(tmp), "PATH": "/usr/bin:/bin"}, check=True)
    cmd = ["bwrap", "--unshare-all", "--die-with-parent", "--clearenv", "--proc", "/proc",
           "--dev", "/dev", "--tmpfs", "/tmp", "--tmpfs", "/home", "--chdir", "/home",
           "--ro-bind", exe, "/probe", "--setenv", "LD_LIBRARY_PATH", "/ytk",
           "--setenv", "HOME", "/home", "--setenv", "PATH", "/xbin:/usr/bin:/bin",
           "--setenv", "G_DEBUG", "fatal-criticals"]
    for path in ("/usr", "/etc", "/lib", "/lib64", "/bin"):
        if Path(path).exists():
            cmd += ["--ro-bind", path, path]
    for binary in ("xvfb-run", "Xvfb"):
        src = shutil.which(binary)
        if not src:
            raise RuntimeError(f"Missing {binary} in PATH")
        cmd += ["--ro-bind", src, "/xbin/" + binary]
    for lib in modules:
        cmd += ["--ro-bind", lib.resolve(strict=True), "/ytk/" + lib.name + ".2"]
    subprocess.run([*cmd, "xvfb-run", "-a", "-s", "-screen 0 1280x720x24 -nolisten tcp", "/probe"],
                   check=True, timeout=15)


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--build", type=Path, default=HERE.parents[1] / "build")
    build = cli.parse_args().build.resolve(strict=True)
    os.chdir(HERE.parents[1])
    with tempfile.TemporaryDirectory(prefix="lab-bridge-geometry-") as root:
        test(build, Path(root))
