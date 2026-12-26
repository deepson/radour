# SPDX-License-Identifier: GPL-3.0-or-later
"""Run the installed kit at a different path, with no checkout or Waf tree."""
import argparse
from pathlib import Path
import subprocess


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("kit", type=Path)
    args = parser.parse_args()
    kit = args.kit.resolve(strict=True)
    if not (kit / "host/ardour/system_config").is_file():
        parser.error("build a fresh installed kit first")
    source = Path(__file__).resolve().parents[3]
    target = "/opt/Тест переносимости/GPUI"
    cmd = ["bwrap", "--die-with-parent", "--unshare-net", "--unshare-pid", "--clearenv",
           "--dev", "/dev", "--proc", "/proc", "--tmpfs", "/tmp", "--tmpfs", "/run"]
    for system in ("/usr", "/bin", "/lib", "/lib64", "/etc"):
        if Path(system).exists():
            cmd += ["--ro-bind", system, system]
    for folder in ("bin", "examples", "host", "start.sh"):
        private = kit / folder
        if private.is_symlink() or any(p.is_symlink() for p in private.rglob("*")):
            parser.error(f"unexpected link in {private}")
        cmd += ["--ro-bind", private, target + "/" + folder]
    cmd += ["--ro-bind", source / "VERSION", "/suite/VERSION",
            "--ro-bind", Path(__file__).with_name("smoke.py").resolve(), "/suite/tools/release/linux/smoke.py",
            "--setenv", "PATH", "/usr/bin:/bin", "--setenv", "LC_ALL", "C.UTF-8",
            "--chdir", "/tmp", "--", "python3", "-IB", "/suite/tools/release/linux/smoke.py", target]
    subprocess.run(cmd, check=True, timeout=300)
    print("PASS relocated GPUI without checkout, build, home or sound devices")


if __name__ == "__main__":
    main()
