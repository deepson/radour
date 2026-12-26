# SPDX-License-Identifier: GPL-3.0-or-later
"""Test isolated LV2 groups. Default to a short smoke series, not a capacity estimate."""
import argparse
import csv
from dataclasses import dataclass, replace
import os
from pathlib import Path
import shlex
import shutil
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
SIZES = (1, 2, 4, 8)
PERIOD_US = 256 * 1_000_000 / 48000


@dataclass(frozen=True)
class Slot:
    # IDs must come from the trusted local graph and launcher. A native
    # runtime must supply an explicit no-prefix ID, not an unknown value.
    branch: str
    index: int
    runtime: str
    prefix: str
    failure_domain: str
    isolation: str
    linear: bool


def compatible(chain):
    """Necessary topology gates, never a request to change a running graph."""
    if len(chain) not in SIZES[1:]:
        return False
    first = chain[0]
    identity = (first.branch, first.runtime, first.prefix, first.failure_domain)
    return bool(all(identity) and first.index >= 0 and all(
        (n.branch, n.runtime, n.prefix, n.failure_domain) == identity
        and n.index == first.index + i and n.linear and n.isolation == "auto"
        for i, n in enumerate(chain)))


def candidate(chain, rows):
    """Conservative experimental criteria for one matching host configuration."""
    if not compatible(chain):
        return "separate"
    trials = {}
    for row in rows:
        if row["nodes"] == len(chain):
            trial = trials.setdefault(row["repeat"], {})
            key = row["mode"], row["layout"]
            if key in trial:
                raise ValueError(f"duplicate result {key}")
            trial[key] = row
    if len(trials) < 3:
        return "insufficient"
    for trial in trials.values():
        sizes = {r["blocks"] for r in trial.values()}
        if len(trial) != 4 or len(sizes) != 1 or min(sizes) < 4096:
            return "insufficient"
        a, b = trial["roundtrip", "group"], trial["roundtrip", "separate"]
        live, other = trial["paced", "group"], trial["paced", "separate"]
        if (a["late"] or live["late"] or live["dry"] or live["mismatch"]
                or a["p99_us"] > min(b["p99_us"], 0.8 * PERIOD_US)
                or a["p50_us"] > 0.9 * b["p50_us"]
                or a["cpu_us_block"] > 0.9 * b["cpu_us_block"]
                or live["p99_us"] > other["p99_us"]
                or live["cpu_us_block"] > other["cpu_us_block"]
                or live["child_rss_kib"] >= other["child_rss_kib"]):
            return "separate"
    return "candidate"


def test_policy():
    a = Slot("voice", 0, "native-v1", "native:none", "dialogue", "auto", True)
    b = replace(a, index=1)
    if not compatible([a, b]) or candidate([a, b], []) != "insufficient":
        raise RuntimeError("an eligible pair still requires measurements")
    for change in (dict(prefix="other"), dict(runtime="other"), dict(branch="parallel"),
                   dict(index=2), dict(isolation="manual"), dict(linear=False),
                   dict(failure_domain="other"), dict(prefix="")):
        if compatible([a, replace(b, **change)]):
            raise RuntimeError(f"unsafe grouping allowed: {change}")
    # Unit fixtures for the decision function only, never benchmark input.
    rows = []
    for repeat in range(3):
        for mode in ("paced", "roundtrip"):
            for layout, value in (("separate", 100), ("group", 80)):
                rows.append(dict(repeat=repeat, mode=mode, nodes=2, layout=layout,
                                 blocks=4096, late=0, dry=0, mismatch=0, p50_us=value,
                                 p99_us=value, cpu_us_block=value, child_rss_kib=value))
    if (candidate([a, b], rows) != "candidate" or candidate([a, b], rows[:-1]) != "insufficient"
            or candidate([a, replace(b, isolation="manual")], rows) != "separate"):
        raise RuntimeError("decision gates failed")
    for mode, change in (("paced", dict(dry=1)), ("paced", dict(cpu_us_block=101)),
                         ("roundtrip", dict(late=1)), ("roundtrip", dict(p50_us=91)),
                         ("roundtrip", dict(p99_us=101))):
        bad = [dict(r, **change) if (r["mode"], r["layout"], r["repeat"]) == (mode, "group", 2)
               else r for r in rows]
        if candidate([a, b], bad) != "separate":
            raise RuntimeError(f"unsafe result accepted: {change}")
    print("PASS topology, runtime, prefix, failure domain, manual and measurement gates", flush=True)


def build_and_verify(tmp, env):
    bundle = tmp / "group.lv2"
    subprocess.run([sys.executable, "-B", HERE / "check.py", "--groups", "--build-only", bundle],
                   check=True, env=env)
    compiler = [env["CXX"], "-std=c++17", "-Wall", "-Wextra", "-Wpedantic", "-O2"]
    pkg = shlex.split(subprocess.check_output(
        ["pkg-config", "--cflags", "--libs", "lilv-0", "lv2"], env=env, text=True))
    driver = tmp / "driver"
    subprocess.run([*compiler, "-pthread", "group_test.cc", "process.cc",
                    *["-isystem" + v[2:] if v.startswith("-I") else v for v in pkg],
                    "-o", driver], cwd=HERE, check=True, env=env)
    subprocess.run([driver, bundle, "verify"], cwd=tmp, check=True, env=env, timeout=20)
    fault = tmp / "fault.lv2"
    shutil.copytree(bundle, fault)
    subprocess.run([*compiler, "-fPIC", "-shared", "-DBRIDGE_TEST_NODE",
                    "-I", HERE.parents[2] / "libs/ardour", "gain.cc", "-o", fault / "gain.so"],
                   cwd=HERE, check=True, env=env)
    subprocess.run([driver, fault, "fault"], cwd=tmp, check=True, env=env, timeout=10)
    return driver, bundle


def measure(tmp, env, driver, bundle, repeat, mode, nodes, layout, blocks, raw):
    hosts = nodes if layout == "separate" else 1
    args = [driver, bundle, mode, str(nodes), str(hosts), str(blocks)]
    output = subprocess.check_output(args, cwd=tmp, env=env, text=True, timeout=15 + blocks * .02)
    lines = [tuple(map(int, row.split(","))) for row in output.splitlines()]
    if len(lines) != blocks + 1 or any(len(row) != 5 for row in lines):
        raise RuntimeError("incomplete sample series")
    wall, parent, workers, parent_rss, child_rss = lines[0]
    samples = lines[1:]
    if raw:
        raw.writerows((repeat, mode, nodes, layout, i, *s) for i, s in enumerate(samples))
    full, call, late, dry, mismatch = zip(*samples)
    ordered = sorted(full)

    def percentile(p):
        return ordered[(len(ordered) * p + 99) // 100 - 1] / 1000

    return dict(repeat=repeat, mode=mode, nodes=nodes, layout=layout, hosts=hosts, blocks=blocks,
                latency_frames=hosts * 1024 if mode == "paced" else 0,
                p50_us=percentile(50), p95_us=percentile(95), p99_us=percentile(99),
                max_us=max(full) / 1000, call_max_us=max(call) / 1000,
                late=sum(x > 0 for x in late), dry=sum(dry), mismatch=sum(mismatch),
                wall_ns=wall, parent_cpu_ns=parent, child_cpu_ns=workers,
                cpu_us_block=round((parent + workers) / blocks / 1000, 3),
                parent_rss_kib=parent_rss, child_rss_kib=child_rss)


def run(args, tmp, raw, summary):
    env = dict(PATH=os.environ["PATH"], CXX=os.environ.get("CXX", "c++"), HOME=tmp,
               XDG_CACHE_HOME=tmp, XDG_CONFIG_HOME=tmp, XDG_DATA_HOME=tmp,
               TMPDIR=tmp, LC_ALL="C", LV2_PATH=tmp)
    test_policy()
    driver, bundle = build_and_verify(tmp, env)
    if args.tests_only:
        return
    rows = []
    if raw:
        raw.writerow(("repeat", "mode", "nodes", "layout", "index", "full_ns",
                      "call_ns", "late_ns", "dry", "mismatch"))
    print("mode       n layout       p50/us    p95/us    p99/us  CPU us/b  RSS/KiB* late dry diff", flush=True)
    for repeat in range(1, args.repeats + 1):
        for mode in ("roundtrip", "paced"):
            for index, nodes in enumerate(SIZES):
                order = ("group", "separate")
                if (index + repeat) % 2:
                    order = order[::-1]
                for layout in order:
                    row = measure(tmp, env, driver, bundle, repeat, mode, nodes, layout, args.blocks, raw)
                    if summary:
                        if not rows:
                            summary.writerow(row.keys())
                        summary.writerow(row.values())
                    rows.append(row)
                    print("{mode:10} {nodes} {layout:8} {p50_us:9.2f} {p95_us:9.2f} {p99_us:9.2f} "
                          "{cpu_us_block:9.2f} {child_rss_kib:9} {late:4} {dry:3} {mismatch:4}".format(**row),
                          flush=True)
    print("* Sum of child RSS, shared pages counted in each process.")
    for n in SIZES:
        slots = [Slot("serial", i, "native-v1", "native:none", "test", "auto", True) for i in range(n)]
        print(f"n={n}: {candidate(slots, rows)} (synthetic chain only)")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tests-only", action="store_true")
    parser.add_argument("--blocks", type=int, default=32, help="measured packets per configuration")
    parser.add_argument("--repeats", type=int, default=1, help="paired runs with alternating order")
    parser.add_argument("--output", type=Path, help="new directory for raw samples and summary CSV")
    opts = parser.parse_args()
    if not 8 <= opts.blocks <= 1_000_000 or not 1 <= opts.repeats <= 100:
        parser.error("expected 8..1000000 blocks and 1..100 repeats")
    with tempfile.TemporaryDirectory(prefix="lab-groups-") as directory:
        if opts.output and not opts.tests_only:
            opts.output.mkdir()
            with (opts.output / "samples.csv").open("x", newline="") as raw_file, \
                    (opts.output / "summary.csv").open("x", newline="") as summary_file:
                run(opts, Path(directory), csv.writer(raw_file), csv.writer(summary_file))
        else:
            run(opts, Path(directory), None, None)
