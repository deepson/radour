#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Build a private LADSPA fixture, run its Linux IPC tests and emit CSV."""

import argparse
import csv
import io
import os
from pathlib import Path
import resource
import subprocess
import sys
import tempfile


LAYOUTS = {
    # Chains, instances per chain, external processes.
    "single": (1, 1, 1),
    "four_together": (1, 4, 1),
    "four_serial": (1, 4, 4),
    "four_lanes_shared": (4, 1, 1),
    "four_lanes_separate": (4, 1, 4),
    "two_chains_shared": (2, 4, 1),
    "two_chains_separate": (2, 4, 2),
}


def validate(report, blocks):
    expected = {(layout, n) for layout in LAYOUTS for n in (64, 128, 256, 1024)}
    page_bytes = None
    for row in csv.DictReader(io.StringIO(report)):
        name = row.pop("layout")
        fields = {k: int(v) for k, v in row.items()}
        expected.remove((name, fields["frames"]))
        layout = fields["chains"], fields["plugins_per_chain"], fields["hosts"]
        if layout != LAYOUTS[name] or fields["blocks"] != blocks:
            raise ValueError(f"Bad layout or block count for {name}")
        if page_bytes is None:
            page_bytes = fields["mapped_bytes"] // fields["hosts"]
        if not page_bytes or fields["mapped_bytes"] != page_bytes * fields["hosts"]:
            raise ValueError(f"Inconsistent mapping size for {name}")
        if not (0 < fields["batch_p50_ns"] <= fields["batch_p95_ns"] <= fields["batch_p99_ns"]
                and fields["copy_p50_ns"] > 0 and fields["local_dsp_p50_ns"] > 0
                and fields["worker_cpu_mean_ns"] > 0):
            raise ValueError(f"Invalid timing for {name}")
    if expected:
        raise ValueError(f"Missing reports: {sorted(expected)}")


def validate_smooth(report, blocks, compare):
    paths = ("live", "smooth") if compare else ("smooth",)
    sizes_to_check = (32, 64, 128, 256, 1024) if compare else (64, 128, 256, 1024)
    expected = {(path, mode, nodes, n) for path in paths for mode in ("sparse", "dense", "timeout")
                for nodes in (1, 2, 4) for n in sizes_to_check}
    sizes = set()
    for row in csv.DictReader(io.StringIO(report)):
        path = row.pop("path") if compare else "smooth"
        mode = row.pop("mode")
        f = {k: int(v) for k, v in row.items()}
        expected.remove((path, mode, f["nodes"], f["frames"]))
        sizes.add(f["client_bytes"])
        if not (f["latency_frames"] == (1 if path == "live" else 2) * f["frames"] and f["blocks"] == blocks
                and f["events"] == (2 * f["nodes"] + 5 if mode == "sparse" else 64)
                and f["allocations"] == 0 and 0 < f["client_p50_ns"] <= f["client_p99_ns"]
                and (f["roundtrip_p50_ns"] == 0 if mode == "timeout"
                     else f["roundtrip_p50_ns"] >= f["client_p50_ns"])):
            raise ValueError(f"Bad smooth client result for {mode}: {f}")
    if expected or len(sizes) != 1 or not 0 < sizes.pop() <= 304 * 1024:
        raise ValueError(f"Missing reports or unstable memory usage: {expected}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--blocks", type=int, default=8, help="timed batches per layout and frame size")
    parser.add_argument("--ubsan", action="store_true", help="check for undefined behavior, ignore timings")
    path = parser.add_mutually_exclusive_group()
    path.add_argument("--latency", action="store_true", help="compare one/two blocks and test strict export")
    path.add_argument("--smooth", action="store_true", help="test fixed latency and smooth timeout bypass")
    args = parser.parse_args()
    if not 1 <= args.blocks <= 1_000_000:
        parser.error("--blocks must be in [1, 1000000]")

    src = Path(__file__).resolve().parent
    includes = src.parents[2] / "libs" / "ardour"
    flags = [os.environ.get("CXX", "c++"), "-std=c++17", "-O2", "-ffp-contract=off",
             "-Wall", "-Wextra", "-Werror", "-I", includes, "-I", src]
    if args.ubsan:
        flags += ["-fsanitize=undefined", "-fno-sanitize-recover=all", "-fno-omit-frame-pointer"]
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    with tempfile.TemporaryDirectory(prefix="lab-chains-") as work:
        env = dict(PATH=os.environ.get("PATH", os.defpath), HOME=work, TMPDIR=work, LC_ALL="C")

        def build(source, *opts):
            subprocess.run([*flags, src / source, *opts], cwd=work, env=env, check=True)

        build("ring.cc", "-c", "-o", "ring.o")
        build("chain_effect.cc", "-fPIC", "-shared", "-o", "chain_effect.so")
        build("chain_worker.cc", "ring.o", "-ldl", "-o", "chain_worker")
        command = ["./chain_probe", str(args.blocks)]
        if args.smooth or args.latency:
            command.append("latency" if args.latency else "smooth")
            build("smooth_client.cc", "-c", "-o", "smooth_client.o")
            objects = ["smooth_client.o", "ring.o"]
            if not args.ubsan:
                # Reject hidden dependencies on allocators, blocking calls or OS services.
                subprocess.run(["ld", "-r", *objects, "-o", "client.o"], cwd=work, env=env, check=True)
                symbols = subprocess.check_output(["nm", "-u", "client.o"], cwd=work, env=env, text=True)
                imports = {line.split()[-1] for line in symbols.splitlines() if line.strip()}
                if imports - {"memcpy", "memmove", "memset"}:
                    raise RuntimeError(f"Review client imports: {sorted(imports)}")
                print("client.o imports", sorted(imports), file=sys.stderr)
            wrapped = ("malloc", "calloc", "realloc", "aligned_alloc", "_Znwm", "_Znam",
                       "_ZnwmSt11align_val_t", "_ZnamSt11align_val_t")
            build("smooth_probe.cc", *objects, "-Wl,-z,now", *[f"-Wl,--wrap={s}" for s in wrapped], "-o", "chain_probe")
        else:
            build("chain_probe.cc", "ring.o", "-ldl", "-o", "chain_probe")
        report = subprocess.check_output(
            command, cwd=work, env=env, text=True,
            timeout=30 + args.blocks // 100,
        )
        if args.smooth or args.latency:
            validate_smooth(report, args.blocks, args.latency)
        else:
            validate(report, args.blocks)
        sys.stdout.write(report)


if __name__ == "__main__":
    main()
