#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Launch only an isolated Xvfb/Dummy test on a fresh two-voice project."""
import argparse
from pathlib import Path
import resource
import subprocess
import tempfile


def run(box, kit, xbin, work, case):
    here = Path(__file__).resolve().parent
    work.mkdir(mode=0o700)
    (work / "runtime").mkdir(mode=0o700)
    args = ["bwrap", "--unshare-all", "--die-with-parent", "--new-session", "--clearenv",
            "--ro-bind", "/usr", "/usr", "--ro-bind", "/etc", "/etc",
            "--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp", "--tmpfs", "/run",
            "--bind", work, "/test", "--chdir", "/test",
            "--ro-bind", box, "/studio", "--tmpfs", "/studio/runtime",
            "--ro-bind", kit / "bin/dawlab-new-project", "/studio/bin/dawlab-new-project",
            "--ro-bind", kit / "share/dawlab/new-project", "/studio/share/dawlab/new-project",
            "--ro-bind", here / "feeds.lua", "/feeds.lua",
            "--ro-bind", here / "scenario.py", "/scenario.py"]
    for folder in ("bin", "lib", "lib64"):
        args += ["--symlink", "usr/" + folder, "/" + folder]
    for folder in ("wine", "yabridge", "lv2", "ladspa", "vst", "vst3", "clap"):
        path = Path("/usr/lib") / folder
        if path.is_dir():
            args += ["--tmpfs", path]
    for binary in Path("/usr/bin").glob("wine*"):
        if binary.is_file() and not binary.is_symlink():
            args += ["--ro-bind", "/dev/null", binary]
    for binary in ("Xvfb", "xvfb-run"):
        args += ["--ro-bind", xbin / binary, "/xbin/" + binary]
    for kind, plugins in (("backends", ["libdummy_audiobackend.so"]),
                          ("LV2", ["a-comp.lv2", "a-eq.lv2", "a-reverb.lv2", "reasonablesynth.lv2"])):
        folder = Path("lib/ardour9") / kind
        target = Path("/studio") / folder
        args += ["--tmpfs", target]
        for name in plugins:
            args += ["--ro-bind", box / folder / name, target / name]
        args += ["--remount-ro", target]
    env = {"HOME": "/test/home", "LANG": "ru_RU.UTF-8", "LC_ALL": "ru_RU.UTF-8",
           "XDG_RUNTIME_DIR": "/test/runtime", "PATH": "/xbin:/usr/bin", "GDK_BACKEND": "x11",
           "ARDOUR_BACKEND_PATH": "/studio/lib/ardour9/backends", "XDG_SESSION_TYPE": "x11",
           "OMP_NUM_THREADS": "1", "TZ": "UTC", "NO_AT_BRIDGE": "1"}
    for key, value in env.items():
        args += ["--setenv", key, value]
    args += ["xvfb-run", "-a", "-n", "239", "-s", "-screen 0 1920x1080x24 -nolisten tcp",
             "dbus-run-session", "--", "python3", "-IBu", "/scenario.py", case]
    result = subprocess.run(args, timeout=120, env={"PATH": "/usr/bin:/bin"})
    if result.returncode:
        raise SystemExit(result.returncode)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("box", "kit", "xbin"):
        parser.add_argument("--" + name, type=Path, required=True)
    parser.add_argument("--case", choices=("all", "tones", "speech"), default="all")
    opt = parser.parse_args()
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    with tempfile.TemporaryDirectory(prefix="qa10-", dir="/tmp") as directory:
        for case in (("tones", "speech") if opt.case == "all" else (opt.case,)):
            run(*(p.resolve(strict=True) for p in (opt.box, opt.kit, opt.xbin)), Path(directory) / case, case)
