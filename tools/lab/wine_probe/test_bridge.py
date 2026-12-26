#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Build a native synthetic child and exercise the pinned Pipe and Asio code, with no plugin or Wine."""
import argparse
import importlib.util
from pathlib import Path
import subprocess
import tempfile

spec = importlib.util.spec_from_file_location("build", Path(__file__).with_name("build_bridge.py"))
build = importlib.util.module_from_spec(spec)
spec.loader.exec_module(build)
SELFTEST = "a39c05d6abfd7987d8cbac45eecf4dfd5664195e8a928362d48ded38d8c4250e"


def test(archives, work):
    with tempfile.TemporaryDirectory(dir=work, prefix="lab-selftest-") as name:
        root = Path(name)
        env = {"HOME": name, "TMPDIR": name, "PATH": "/usr/bin:/bin", "LC_ALL": "C"}
        flags, _ = build.unpack(archives, root)
        for filename, digest in [("ack_tracking.h", build.TRACK_SHA), ("bridge_selftest.cc", SELFTEST)]:
            local = root / filename
            local.write_bytes((build.HERE / filename).read_bytes())
            build.check(build.sha(local) == digest, f"review {filename}")
        subprocess.run(["/usr/bin/g++", *flags, "-I.", '-DASIO_CUSTOM_HANDLER_TRACKING="ack_tracking.h"',
                        "bridge_selftest.cc", "src/common/process.cpp", "-o", "native-test"], cwd=root,
                       stdin=subprocess.DEVNULL, env=env, timeout=90, check=True)
        for _ in range(3):
            run = subprocess.run([root / "native-test"], cwd=root, env=env, stdin=subprocess.DEVNULL,
                                 capture_output=True, timeout=5, check=True)
            expected = [f"LAB_VST2_ACK registered=1 ready={n} other=1 error_or_hup=0" for n in (128, 0)]
            build.check(not run.stdout and run.stderr.decode().splitlines() == expected, "invalid native counters")
        print("PASS ×3: self-spawn, stdout, stderr, 128/0 ACK events, independent log and stop")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    cli.add_argument("--archives", type=Path, required=True)
    cli.add_argument("--work", type=Path, required=True)
    args = cli.parse_args()
    test(args.archives, args.work.resolve(strict=True))
