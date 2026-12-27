# SPDX-License-Identifier: GPL-3.0-or-later
"""Negative JACK test. One late VST2 reply must not yield a successful checkpoint."""
import argparse
import json
from pathlib import Path
import subprocess as sp
import tempfile
from unittest.mock import patch

import benchmark
import paired


def delayed_fixture(probe):
    build(probe)
    ui = paired.LAB/"ui_win_probe"
    code = (ui/"probe.c").read_text()
    marker = "    const float gain = get(effect, 0);"
    assert code.count(marker) == 2
    # In the isolated run, only slot 0 starts at gain .5. The first call
    # processes an impulse, the next 375 blocks warm up the JACK client.
    code = code.replace(marker, marker + """
    static unsigned calls;
    if (gain == .5f && ++calls == 400) Sleep(5);
""", 1)
    source = probe/"late.c"
    source.write_text(code)
    sp.run(["x86_64-w64-mingw32-gcc", "-std=c11", "-O2", "-fno-fast-math", "-I", paired.INCLUDE,
            "-I", ui, "-DUNICODE", "-ffreestanding", "-fno-stack-protector", "-nostdlib",
            "-shared", "-Wl,--entry,0,--no-insert-timestamp,--exclude-all-symbols,-s",
            "-o", "Click.dll", source, "-luser32", "-lgdi32", "-lkernel32"], cwd=probe, check=True)


build = paired.compile_fixture
if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--gpui", type=Path, required=True)
    parser.add_argument("--wine", type=Path, required=True)
    parser.add_argument("--xbin", type=Path, default=Path("/usr/bin"))
    parser.set_defaults(gui=False, normal=True, rtkit=False, compare=False, pairs=1, limit=1,
                        block=128, cycles=500, stop_file=None)
    opt = parser.parse_args()
    with tempfile.TemporaryDirectory() as work, patch.object(paired, "compile_fixture", delayed_fixture):
        opt.results = Path(work)
        try:
            paired.run(opt, benchmark.sandbox, benchmark.DISPLAY)
        except RuntimeError as err:
            if "PAIR_FAILURE" not in str(err):
                raise
        else:
            raise AssertionError("late worker escaped PCM verification")
        assert not list(opt.results.glob("*-isolated.json"))
        rejected, = opt.results.glob("rejected-*.json")
        failure = json.loads(rejected.read_bytes())
        assert failure["reason"] == "pcm_mismatch" and not failure["valid"], failure
        assert failure["first_bad_cycle"] == 23 and failure["block_size"] == 128, failure
        assert failure["first_bad_processing_ns"] >= 2400000, failure
        assert 0 < failure["missing_exchanges_by_slot"][0] < 20, failure
        assert failure["last_bad_cycle"] < 499, "the transient became permanent"
        print("PASS detected late RPC before publication", json.dumps(failure))
