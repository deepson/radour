#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Deterministic IPC deadline comparison, without timing or scheduler tuning."""

import argparse
import csv
import io
import os
from pathlib import Path
import resource
import subprocess
import sys
import tempfile


def validate(data):
    expected = {(policy, hosts, n) for policy in ("sync", "bounded", "pipeline")
                for hosts in (1, 4) for n in (32, 64, 128, 256, 1024)}
    sizes = set()
    for row in csv.DictReader(io.StringIO(data)):
        policy, outcome = row.pop("policy"), row.pop("outcome")
        f = {key: int(value) for key, value in row.items()}
        hosts, n = f["hosts"], f["frames"]
        expected.remove((policy, hosts, n))
        sync = policy == "sync"
        sizes.add(f.pop("group_bytes"))
        want = dict(hosts=hosts, frames=n, latency_frames=n if policy == "pipeline" else 0,
                    first_probes=hosts, due_probes=64 if policy == "bounded" else hosts,
                    blocked_checks=65 if sync else 0, explicit_offs=0 if sync else hosts,
                    recovery_epoch=1 if sync else 2, allocations=0)
        if f != want or outcome != ("wet" if sync else "fallback"):
            raise ValueError(f"{policy}: {f} != {want} or unexpected outcome {outcome}")
    if expected or len(sizes) != 1 or not 0 < sizes.pop() < 112 * 1024:
        raise ValueError(f"Missing reports or invalid memory footprint: {expected}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--ubsan", action="store_true", help="undefined behavior checks")
    args = parser.parse_args()
    src = Path(__file__).resolve().parent
    flags = [os.environ.get("CXX", "c++"), "-std=c++17", "-Wall", "-Wextra", "-Werror",
             "-O2", "-ffp-contract=off", "-isystem", src.parents[2] / "libs" / "vst3"]
    if args.ubsan:
        flags += ["-fsanitize=undefined", "-fno-sanitize-recover=all"]
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    with tempfile.TemporaryDirectory(prefix="lab-deadlines-") as work:
        env = dict(PATH=os.environ.get("PATH", os.defpath), HOME=work, TMPDIR=work, LC_ALL="C")

        def command(argv):
            return subprocess.check_output(argv, cwd=work, env=env, text=True, timeout=30)

        objects = []
        for name in ("ring", "vst_ipc", "deadline_client"):
            objects.append(name + ".o")
            command([*flags, "-c", src / (name + ".cc"), "-o", objects[-1]])
        if not args.ubsan:
            command(["ld", "-r", *objects, "-o", "rt.o"])
            symbols = command(["nm", "-u", "rt.o"])
            imports = {line.split()[-1] for line in symbols.splitlines() if line.strip()}
            # Retain the compiler’s stack-corruption abort guard.
            if imports - {"memcpy", "memmove", "memset", "__stack_chk_fail"}:
                raise RuntimeError(f"Review RT imports: {sorted(imports)}")
            print("rt.o imports", sorted(imports), file=sys.stderr)
        wrapped = ("malloc", "calloc", "realloc", "aligned_alloc", "_Znwm", "_Znam",
                   "_ZnwmSt11align_val_t", "_ZnamSt11align_val_t")
        command([*flags, src / "deadline_probe.cc", *objects, "-Wl,-z,now",
                 *[f"-Wl,--wrap={s}" for s in wrapped], "-o", "deadline"])
        report = command(["./deadline"])
        validate(report)
        sys.stdout.write(report)


if __name__ == "__main__":
    main()
