# SPDX-License-Identifier: GPL-3.0-or-later
"""Exercise a recoverable, a capture-critical and a severely late VST2 reply."""
import argparse
import json
from pathlib import Path
import subprocess as sp
import tempfile
from unittest.mock import patch

import benchmark
import paired


def delayed_fixture(probe, delay, setup=False):
    build(probe)
    ui = paired.LAB/"ui_win_probe"
    code = (ui/"probe.c").read_text()
    marker = "    const float gain = get(effect, 0);"
    assert code.count(marker) == 2
    # In the isolated run, only slot 0 starts at gain .5. The first call
    # processes an impulse, the next 375 blocks warm up the JACK client.
    if setup:
        getter = "static float get(AEffect *effect, int index) {"
        assert code.count(getter) == 1
        code = code.replace(getter, getter + """
    static int first = 1;
    if (first) { first = 0; Sleep(DELAY); }
""".replace("DELAY", str(delay)))
    else:
        code = code.replace(marker, marker + """
    static unsigned calls;
    if (gain == .5f && ++calls == 400) Sleep(DELAY);
""".replace("DELAY", str(delay)), 1)
    source = probe/"late.c"
    source.write_text(code)
    sp.run(["x86_64-w64-mingw32-gcc", "-std=c11", "-O2", "-fno-fast-math", "-I", paired.INCLUDE,
            "-I", ui, "-DUNICODE", "-ffreestanding", "-fno-stack-protector", "-nostdlib",
            "-shared", "-Wl,--entry,0,--no-insert-timestamp,--exclude-all-symbols,-s",
            "-o", "Click.dll", source, "-luser32", "-lgdi32", "-lkernel32"], cwd=probe, check=True)


build = paired.compile_fixture


def parameter_setup(opt):
    with tempfile.TemporaryDirectory() as work, patch.object(
            paired, "compile_fixture", lambda probe: delayed_fixture(probe, 5, True)):
        opt.record_flag = False
        opt.block = 64
        opt.results = Path(work)
        opt.limit = 2
        paired.run(opt, benchmark.sandbox, benchmark.DISPLAY)
        for variant in ("isolated", "grouped"):
            row = json.loads((opt.results/f"64-closed-01-{variant}.json").read_bytes())
            assert row["valid"] and not row["skipped_calls"]
        print("PASS 5 ms parameter initialization, independent slots, chunks and PCM")


def exercise(opt, delay, recording, expect_loss):
    opt.record_flag = recording
    with tempfile.TemporaryDirectory() as work, patch.object(
            paired, "compile_fixture", lambda probe: delayed_fixture(probe, delay)):
        opt.results = Path(work)
        if not expect_loss:
            paired.run(opt, benchmark.sandbox, benchmark.DISPLAY)
            row = json.loads((opt.results/"128-closed-01-isolated.json").read_bytes())
            assert row["valid"] and row["late_replies"] >= 1 and not row["skipped_calls"]
            assert row["max_call_ns_by_slot"][0] >= 2400000
            assert not list(opt.results.glob("rejected-*.json"))
            print("PASS complete playback reply retained and counted", delay)
            return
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
        # A stopped capture worker must leave 600 us for the rest of this
        # 128/48k block. Playback still gets the complete 19.2 ms window.
        lower_bound = 128*1_000_000_000//48000 - 600_000 if recording else 19_200_000
        assert failure["first_bad_calls_ns"][0] >= lower_bound, failure
        assert failure["skipped_calls"] == sum(failure["missing_exchanges_by_slot"])
        assert failure["missing_exchanges_by_slot"][1:] == [0, 0, 0], failure
        assert 0 < failure["missing_exchanges_by_slot"][0] < 20, failure
        assert failure["last_bad_cycle"] < 499, "the transient became permanent"
        print("PASS detected missing DSP", recording, delay, failure["skipped_calls"])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--gpui", type=Path, required=True)
    parser.add_argument("--wine", type=Path, required=True)
    parser.add_argument("--xbin", type=Path, default=Path("/usr/bin"))
    parser.add_argument("--parameter-setup", action="store_true", help="delay first VST2 getParameter on the loader thread")
    parser.set_defaults(gui=False, normal=True, rtkit=False, compare=False, pairs=1, limit=1,
                        block=128, cycles=500, stop_file=None)
    opt = parser.parse_args()
    if opt.parameter_setup:
        parameter_setup(opt)
        raise SystemExit(0)
    exercise(opt, 5, True, True)
    exercise(opt, 5, False, False)
    exercise(opt, 32, False, True)
