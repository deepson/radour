#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Compare Rust region audio with an installed libardour and synthetic stereo session."""
import argparse
import hashlib
import os
from pathlib import Path
import subprocess as sp
import sys
import tempfile

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / "experiments"))
sys.dont_write_bytecode = True
import pending_experiment as lab


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--compile-only", action="store_true")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="radour-region-") as directory:
        work = Path(directory)
        prefix = lab.build(work, probe_source=(HERE / "region_audio.cc").read_text())
        for name in ("ardour", "evoral"):
            so = f"lib{name}.so"
            installed = prefix / "lib/ardour9" / so
            built = lab.REPO / "build/libs" / name / so
            digest = hashlib.sha256(installed.read_bytes()).hexdigest()
            if digest != hashlib.sha256(built.read_bytes()).hexdigest():
                raise RuntimeError(f"Install the current Waf build of {so} in the test prefix")
            print(so, digest, flush=True)
        if args.compile_only:
            return
        fixture = lab.stop.test_pcm
        seed = fixture.seed_session(work, prefix / "bin", fixture.reference_audio()["24"])
        session = work / "test" / "Base"
        lab.stop.make_fixture(seed, session, 1)
        meta = work / "regions.txt"
        pcm = work / "blocks.f32"
        sp.run(
            [work / "native", session, meta, pcm], check=True, timeout=90,
            env=lab.isolated_env(work / "profile", prefix), cwd=work,
        )
        sp.run(
            [lab.REPO / "rust-daw/dev.sh", "test", "--locked", "--release", "-p",
             "daw-lab-audio", "--test", "region_audio", "--", "--ignored", "--nocapture"],
            env=dict(os.environ, RADOUR_REGIONS=str(work)), cwd=lab.REPO, check=True,
        )


if __name__ == "__main__":
    main()
