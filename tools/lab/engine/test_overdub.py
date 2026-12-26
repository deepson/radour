# SPDX-License-Identifier: GPL-3.0-or-later
"""Linux regression for REC-08. No hardware ports or user server accessible."""
import json
import os
from pathlib import Path
import subprocess as sp
import sys
import tempfile
import time

CONFIG = """
context.properties = {
  default.clock.rate = 48000
  default.clock.quantum = QUANTUM
  default.clock.min-quantum = QUANTUM
  default.clock.max-quantum = QUANTUM
}
context.objects = [
 { factory = adapter args = {
    factory.name = support.null-audio-sink node.name = synthetic-input
    media.class = Audio/Source/Virtual audio.position = [ MONO ]
    adapter.auto-port-config = { mode = dsp monitor = true position = preserve }
 } }
 { factory = adapter args = {
    factory.name = support.null-audio-sink node.name = null-output
    media.class = Audio/Sink audio.position = [ FL FR ]
    adapter.auto-port-config = { mode = dsp monitor = true position = preserve }
 } }
]
"""


def in_sandbox():
    assert Path(__file__) == Path("/loop.py")
    assert not Path("/dev/snd").exists()
    assert os.environ["HOME"] == "/test/home"
    assert os.environ["XDG_RUNTIME_DIR"] == "/test/runtime"
    config = Path.home() / ".config/pipewire/pipewire.conf.d"
    config.mkdir(parents=True)
    (config / "80-loop.conf").write_text(CONFIG.replace("QUANTUM", os.environ["LAB_QUANTUM"]))
    children = []
    try:
        for program in ("pipewire", "wireplumber"):
            children.append(sp.Popen([program], stderr=sp.DEVNULL))
            time.sleep(.6)
        sp.run(["pw-link", "null-output:monitor_FL", "synthetic-input:input_MONO"],
               check=True, timeout=5)
        sp.run(["/test-audio", "--exact", "synthetic_loop", "--ignored", "--nocapture"],
               check=True, timeout=12)
    finally:
        for child in reversed(children):
            child.terminate()
            child.wait(timeout=5)


def run():
    root = Path(__file__).resolve().parents[3]
    build = sp.check_output([
        "cargo", "test", "--locked", "--manifest-path", root / "rust-daw/Cargo.toml",
        "-p", "daw-lab-audio", "--test", "overdub", "--no-run", "--message-format=json",
    ], text=True)
    binary, = [line["executable"] for line in map(json.loads, build.splitlines())
               if line.get("executable") and line["target"]["name"] == "overdub"]
    for quantum in (128, 256, 1024):
        with tempfile.TemporaryDirectory() as work:
            for name in ("runtime", "home"):
                (Path(work) / name).mkdir(mode=0o700)
            args = ["bwrap", "--die-with-parent", "--unshare-net", "--unshare-pid", "--clearenv"]
            for path in ("/usr", "/etc", "/bin", "/lib", "/lib64"):
                if Path(path).exists():
                    args.extend(["--ro-bind", path, path])
            sp.run(args + [
                "--dev", "/dev", "--proc", "/proc", "--tmpfs", "/tmp", "--tmpfs", "/run",
                "--bind", work, "/test", "--ro-bind", binary, "/test-audio",
                "--ro-bind", Path(__file__).resolve(), "/loop.py",
                "--setenv", "XDG_RUNTIME_DIR", "/test/runtime", "--setenv", "HOME", "/test/home",
                "--setenv", "PATH", "/usr/bin:/bin", "--setenv", "LANG", "C.UTF-8",
                "--setenv", "LAB_QUANTUM", str(quantum), "--chdir", "/test",
                "dbus-run-session", "--", "python3", "-IB", "/loop.py", "--private",
            ], check=True, timeout=30)


if __name__ == "__main__":
    if sys.argv[1:] == ["--private"]:
        in_sandbox()
    else:
        run()
