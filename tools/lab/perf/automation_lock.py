#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Run the automation reader regression with a private Waf/Dummy fixture."""
import filecmp
from pathlib import Path
import subprocess as sp
import sys
import tempfile

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "experiments"))
import pending_experiment as lab


def main():
    with tempfile.TemporaryDirectory(prefix="radour-automation-lock-") as directory:
        work = Path(directory)
        prefix = lab.build(work, probe_source=Path(__file__).with_suffix(".cc").read_text())
        for name in ("ardour", "evoral"):
            so = f"lib{name}.so"
            if not filecmp.cmp(prefix / "lib/ardour9" / so,
                               lab.REPO / "build/libs" / name / so, shallow=False):
                raise RuntimeError(f"Install the current Waf build of {so} in the test prefix")
        fixture = lab.stop.test_pcm
        seed = fixture.seed_session(work, prefix / "bin", fixture.reference_audio()["24"])
        session = work / "test" / "Base"
        lab.stop.make_fixture(seed, session, 1)
        sp.run([work / "native", session], env=lab.isolated_env(work / "profile", prefix),
               cwd=work, timeout=30, check=True)


if __name__ == "__main__":
    main()
