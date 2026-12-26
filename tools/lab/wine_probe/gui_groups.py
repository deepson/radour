#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Four fixed ClickProbe VST2s, matched closed/open Xvfb windows, separate vs grouped."""
import argparse
import hashlib
from pathlib import Path
import re
import subprocess as sp
import sys
import tempfile

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import current_probe as current
sys.path.insert(0, str(HERE.parent / "ui_win_probe"))
import private_click

runner, series, require = current.runner, current.series, current.require
ORDER = [(False, "isolated"), (False, "shared"), (True, "shared"), (True, "isolated")]
ORDER += ORDER[::-1]


def prepare(studio, xvfb, temp):
    _, base = current.stage(studio, xvfb, temp)
    ui = HERE.parent / "ui_win_probe"
    private_click.load(ui / "build.py").build(temp / "fixture")
    require(runner.sha(temp / "fixture/ClickProbe.dll") == private_click.EXPECTED, "unexpected PE hash")
    # Keep the no-UI probe and its control hashes immutable. Insert only in the
    # already verified disposable host, with an explicit identity and GUI bit.
    template = temp / "tree/tools/lab/wine_probe/host.cc"
    text = template.read_text()
    for before, after in (
        ("#include <fstream>", "#include <fstream>\n#include <future>\n#include <thread>\n"
         "#include <X11/Xlib.h>\n#include <X11/Xutil.h>"),
        ("CCONST('L','G','p','1')", "CCONST('L','C','k','1')"),
        ("!(fx->flags & effFlagsHasEditor)", "(fx->flags & effFlagsHasEditor)"),
        ("void run(Entry", '#include "gui_group.h"\nvoid run(Entry'),
        ("    Chain chain;", "    Chain chain;\n    std::vector<Chunk> chunks;"),
        ("        chain.back()->set(state.back());",
         "        chain.back()->set(state.back());\n        chunks.push_back(save_chunk(*chain.back()));"),
        ("        chain.back()->set(state[i]);", "        load_chunk(*chain.back(), chunks.at(i));"),
        ("    std::vector<Buffer> source(banks", """    Editors editors(chain);
    auto worker = std::async(std::launch::async, [&] {
    std::vector<Buffer> source(banks"""),
        (r'\"gui\":false,', r'\"gui\":" << (editors.open ? "true" : "false") << ",'),
        ("\n}\n} // namespace\n\nint main(", """
    });
    editors.pump(worker);
    for (int i = 0; i < instances; ++i)
        check(save_chunk(*chain[i]) == chunks[i], "state drifted during playback");
}
}

int main("""),
        ("        void *module = dlopen", '        check(XInitThreads(), "XInitThreads");\n        void *module = dlopen'),
    ):
        require(text.count(before) == 1, "unexpected host fragment: " + before)
        text = text.replace(before, after)
    host = temp / "group.cc"
    host.write_text(text)
    sp.run(["/usr/bin/g++", "-std=c++17", "-O2", "-fno-fast-math", "-Wall", "-Wextra", "-Werror",
            "-DLAB_PROBE_BRIDGE", "-I", temp / "tree/libs/ardour", "-I", HERE, host, "-o", "group-host",
            "-lX11", "-ldl", "-lcrypto", "-pthread"], check=True, timeout=90, cwd=temp,
           env={"PATH": "/usr/bin:/bin", "LC_ALL": "C", "HOME": str(temp)})
    return {"schema": 1, "runtime_sha256": base["runtime_sha256"], "version": current.VERSION,
            "fixture_sha256": private_click.EXPECTED, "host_sha256": runner.sha(temp / "group-host"),
            "source_sha256": runner.sha(host), "editor_source_sha256": runner.sha(HERE / "gui_group.h"),
            "control": base["native_control"], "auto_grouping_allowed": False}


def arguments(temp, gui, mode, cycles):
    cmd = runner.sandbox(temp, mode, current.BLOCK, cycles, thread_snapshot=True)
    require("--unshare-all" in cmd and "--clearenv" in cmd and "--bind" not in cmd, "wrong sandbox")
    # Reuse the fixed Gain.dll wrapper path and hence exactly the same group rules.
    for original, new, target in (("probe/Gain64.dll", "fixture/ClickProbe.dll", "/probe/fixture/Gain.dll"),
                                  ("probe/probe-yabridge", "group-host", "/probe/host")):
        pos = cmd.index(str(temp / original))
        require(cmd[pos-1] == "--ro-bind" and cmd[pos+1] == target, "unexpected mount")
        cmd[pos] = str(temp / new)
    if gui:
        pos = cmd.index("--")
        cmd[pos:pos] = ["--setenv", "LAB_GUI_FOUR", "1"]
    return cmd


def check_run(raw, log, gui, mode, cycles):
    result = series.audio(raw, current.BLOCK, cycles, gui=gui)
    markers = re.findall(r"^LAB_CLICK_GROUP visible=(\d+) ticks=(\d+) chunks=4$", log, re.M)
    require(len(markers) == 1, "missing editor check")
    count, ticks = map(int, markers[0])
    require(count == (4 if gui else 0) and (ticks >= cycles // 16 if gui else ticks == 0),
            "missing or stalled editor")
    result.update(runner.verify_mode(log, mode))
    result.update(runner.observations(log, mode, thread_snapshot=True))
    result.update(current.evidence(log, mode))
    require(result["host_count_confirmed"] and result["samples"] == result["pss_samples"] ==
            result["rss_samples"] > 0, "missing host evidence")
    require(series.snapshot_complete(result), "missing scheduler evidence")
    return dict(result, editors=count, ticks=ticks, wake_ns=raw["wake"], chunks=4)


def verify(directory):
    report = series.decode(series.read(directory / "report.json"))
    series.match(report, {"schema": 1, "executed": True, "auto_grouping_allowed": False,
                          "runtime_sha256": current.MANIFEST, "version": current.VERSION,
                          "fixture_sha256": private_click.EXPECTED,
                          "editor_source_sha256": runner.sha(HERE / "gui_group.h")})
    cycles = report["cycles"]
    require(type(cycles) is int and cycles in (512, current.CYCLES), "wrong workload")
    order = ORDER[:4] if cycles == 512 else ORDER
    runs = report["runs"]
    require(len(runs) == len(order), "incomplete comparison")
    seen = set()
    for i, (gui, mode) in enumerate(order):
        tag = f"{i+1:02d}-{'open' if gui else 'closed'}-{mode}"
        raw = series.read(directory / (tag + ".json"))
        log = series.read(directory / (tag + ".log"))
        row = check_run(series.decode(raw), log.decode(errors="replace"), gui, mode, cycles)
        row.update(name=tag, log_sha256=hashlib.sha256(log).hexdigest(),
                   raw_sha256=hashlib.sha256(raw).hexdigest())
        require(current.encode(runs[i]) == current.encode(row), "changed run or sidecar")
        require(row["log_sha256"] not in seen, "duplicate log")
        seen.add(row["log_sha256"])
    return runs


def run(studio, xvfb, out, execute=False, smoke=False):
    studio = studio.resolve(strict=True)
    require(not out.resolve().is_relative_to(studio), "output inside application")
    out.mkdir(mode=0o700)
    out = out.resolve(strict=True)
    cycles = 512 if smoke else current.CYCLES
    with tempfile.TemporaryDirectory(dir=out) as directory:
        temp = Path(directory)
        report = prepare(studio, xvfb, temp)
        report.update(cycles=cycles, executed=False, runs=[])
        if execute:
            for i, (gui, mode) in enumerate(ORDER[:4] if smoke else ORDER):
                tag = f"{i+1:02d}-{'open' if gui else 'closed'}-{mode}"
                print(tag, flush=True)
                logfile = out / (tag + ".log")
                with logfile.open("xb") as log:
                    proc = sp.run(arguments(temp, gui, mode, cycles), cwd=temp, check=True, timeout=150,
                                  env={"PATH": "/usr/bin:/bin", "LC_ALL": "C"},
                                  stdin=sp.DEVNULL, stdout=sp.PIPE, stderr=log)
                rawfile = out / (tag + ".json")
                rawfile.write_bytes(proc.stdout)
                row = check_run(series.decode(proc.stdout), logfile.read_text(errors="replace"), gui, mode, cycles)
                row.update(name=tag, log_sha256=runner.sha(logfile), raw_sha256=runner.sha(rawfile))
                report["runs"].append(row)
                print("PSS KiB", row["hosts_pss_peak_kib"], "p999 ns", row["finish_ns"]["p999"],
                      "miss", row["deadline_misses"], flush=True)
            report["executed"] = True
        (out / "report.json").write_bytes(current.encode(report))
    if execute:
        verify(out)
    return report


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    for name in ("studio", "xvfb", "out"):
        cli.add_argument("--" + name, type=Path)
    cli.add_argument("--verify", type=Path)
    cli.add_argument("--execute", action="store_true")
    cli.add_argument("--smoke", action="store_true")
    args = cli.parse_args()
    inputs = (args.studio, args.xvfb, args.out)
    if args.verify and not any(inputs) and not args.execute and not args.smoke:
        for record in verify(args.verify):
            print(record["name"], record["ticks"], record["hosts_pss_peak_kib"],
                  record["finish_ns"]["p999"], record["deadline_misses"])
    elif not args.verify and all(inputs):
        run(*inputs, args.execute, args.smoke)
    else:
        cli.error("--verify DIR or --studio DIR --xvfb FILE --out NEW_DIR [--execute] [--smoke]")
