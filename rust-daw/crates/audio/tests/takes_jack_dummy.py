# SPDX-License-Identifier: GPL-3.0-or-later
"""Private PipeWire Dummy-Driver + JACK loop. Never run against a user daemon.

Build the takes_jack_dummy example first and pass its executable as argv[1].
Uses the Linux isolation pattern in tools/lab/engine/test_overdub.py.
"""
import json
import os
from pathlib import Path
import subprocess as sp
import sys
import time

ROOT = Path("/tmp/takes")
QUANTUM = 1024


def close(child):
    if child is not None and child.poll() is None:
        child.terminate()
        try:
            child.wait(timeout=3)
        except sp.TimeoutExpired:
            child.kill()
            child.wait(timeout=3)


def private(group):
    if (Path(__file__) != Path("/takes-test.py") or Path("/dev/snd").exists()
            or Path.home() != ROOT / "home"
            or Path(os.environ["XDG_RUNTIME_DIR"]) != ROOT / "runtime"):
        raise RuntimeError("private test namespace required")
    ROOT.mkdir(mode=0o700)
    os.chdir(ROOT)
    (ROOT / "runtime").mkdir(mode=0o700)
    config = ROOT / "home/.config/pipewire/pipewire.conf.d"
    config.mkdir(parents=True)
    (config / "90-takes.conf").write_text("""
context.properties = {
  default.clock.rate = 48000
  default.clock.quantum = QUANTUM
  default.clock.min-quantum = QUANTUM
  default.clock.max-quantum = QUANTUM
}
""".replace("QUANTUM", str(QUANTUM)))
    server = probe = None
    try:
        # No session manager, policy links, device monitors or user runtime.
        server = sp.Popen(["pipewire"])
        deadline = time.monotonic() + 5
        while not Path("runtime/pipewire-0").is_socket():
            if server.poll() is not None or time.monotonic() >= deadline:
                raise RuntimeError("private server did not start")
            time.sleep(.025)
        nodes = json.loads(sp.check_output(["pw-dump"], timeout=4))
        names = {node.get("info", {}).get("props", {}).get("node.name") for node in nodes}
        if "Dummy-Driver" not in names:
            raise RuntimeError("missing dummy driver")
        probe = sp.Popen(["pw-jack", "/takes-dummy"] + (["--group"] if group else []))
        deadline = time.monotonic() + 35
        while not Path("stop-private-server").exists():
            if probe.poll() is not None or time.monotonic() >= deadline:
                raise RuntimeError(f"probe stopped before shutdown test ({probe.poll()})")
            time.sleep(.025)
        close(server)
        if probe.wait(timeout=10) != 0:
            raise RuntimeError("shutdown test failed")
    finally:
        close(probe)
        close(server)


def launch(binary, group):
    args = ["bwrap", "--die-with-parent", "--new-session", "--unshare-net",
            "--unshare-pid", "--unshare-ipc", "--clearenv"]
    for path in ("/usr", "/etc", "/bin", "/lib", "/lib64"):
        if Path(path).exists():
            args.extend(["--ro-bind", path, path])
    args.extend([
        "--dev", "/dev", "--proc", "/proc", "--tmpfs", "/tmp", "--tmpfs", "/run",
        "--ro-bind", Path(binary).resolve(strict=True), "/takes-dummy",
        "--ro-bind", Path(__file__).resolve(), "/takes-test.py",
        "--setenv", "XDG_RUNTIME_DIR", ROOT / "runtime",
        "--setenv", "HOME", ROOT / "home",
        "--setenv", "JACK_NO_START_SERVER", "1",
        "--setenv", "PATH", "/usr/bin:/bin", "--setenv", "LANG", "C.UTF-8",
        "--chdir", "/tmp", "--", "python3", "-IB", "/takes-test.py", "--private",
    ])
    if group:
        args.append("--group")
    sp.run(args, timeout=60, check=True)


if __name__ == "__main__":
    if len(sys.argv) not in (2, 3) or sys.argv[2:] not in ([], ["--group"]):
        raise SystemExit("usage: takes_jack_dummy.py BINARY [--group]")
    if sys.argv[1] == "--private":
        private(len(sys.argv) == 3)
    else:
        launch(sys.argv[1], len(sys.argv) == 3)
