# SPDX-License-Identifier: GPL-3.0-or-later
"""HOST-15. Reproducible, interruptible JACK comparison of two Radour policies."""
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess as sp
import sys
import tempfile
import time

HERE = Path(__file__).resolve().parent
LAB = HERE.parent
INCLUDE = LAB.parents[1]/"libs/ardour"

SCRIPT = r"""
pipewire >/tmp/pw.log 2>&1 &
sleep .4
wireplumber >>/tmp/pw.log 2>&1 &
sleep .5
if [[ $1 != native ]]; then
    wine wineboot.exe -i
    wineserver -w
    mkdir -p /profile/wine/drive_c/VstPlugins
    cp /probe/{Click,Trim}.dll /profile/wine/drive_c/VstPlugins/
    wineserver -p5
fi
exec /probe/paired "$BLOCK" "$CYCLES" "$1"
"""


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def compile_fixture(probe):
    probe = probe.resolve()
    ui = LAB/"ui_win_probe"
    common = ["-O2", "-fno-fast-math", "-I", INCLUDE]
    sp.run(["gcc", "-std=c11", *common, "-shared", "-fPIC", LAB/"wine_probe/gain.c",
            "-o", probe/"ProbeNative.so"], check=True)
    # A distinct ID, nonlinear trim curve, private chunk signature and window
    # class. Keep the existing GUI fixture and its pinned PE test unchanged.
    code = (ui/"probe.c").read_text()
    for old, new in (("'L', 'C', 'k', '1'", "'L', 'T', 'r', '2'"),
                     ("0x31434c44u", "0x32544c44u"), ("Lab Click Probe", "Lab Trim Probe"),
                     ("const float gain = get(effect, 0);", "const float gain = get(effect, 0) * get(effect, 0);")):
        if old not in code:
            raise ValueError(f"probe changed: {old}")
        code = code.replace(old, new)
    (probe/"trim.c").write_text(code)
    (probe/"editor_win32.h").write_text((ui/"editor_win32.h").read_text().replace(
        "LabClickProbeA", "LabTrimProbeA").replace("CLICK PROBE", "TRIM PROBE"))
    for source, name in [(ui/"probe.c", "Click"), (probe/"trim.c", "Trim")]:
        sp.run(["x86_64-w64-mingw32-gcc", "-std=c11", *common, "-I", ui, "-DUNICODE",
                "-ffreestanding", "-fno-stack-protector", "-nostdlib", "-shared",
                # MinGW hashes the output path to select the preferred image base.
                "-Wl,--entry,0,--no-insert-timestamp,--exclude-all-symbols", "-o", name+".dll",
                source, "-luser32", "-lgdi32"], check=True, cwd=probe)
    sp.run(["g++", "-std=c++20", *common, "-Wall", "-Wextra", "-Werror", HERE/"paired.cc",
            "-o", probe/"paired", "-lX11", "-ljack", "-ldl", "-lcrypto", "-pthread"], check=True)
    shutil.copyfile(HERE/"observe.py", probe/"observe.py")


def schedule(pairs):
    for i in range(pairs):
        modes = ("isolated", "grouped")
        for mode in modes[::-1] if i % 2 else modes:
            yield i + 1, mode


def timed_run(cmd, timeout, stop_file):
    deadline = time.monotonic() + timeout
    with sp.Popen(cmd, text=True, stdout=sp.PIPE, stderr=sp.PIPE) as child:
        # bwrap --die-with-parent and a private PID namespace keep the
        # whole disposable graph within the lifetime of this command.
        try:
            while True:
                left = deadline - time.monotonic()
                if left <= 0:
                    raise sp.TimeoutExpired(cmd, timeout)
                if stop_file and stop_file.exists():
                    raise InterruptedError("stop file detected, discarded unfinished arm")
                try:
                    out, err = child.communicate(timeout=min(2., left))
                    return sp.CompletedProcess(cmd, child.returncode, out, err)
                except sp.TimeoutExpired:
                    continue
        finally:
            if child.poll() is None:
                child.kill()
                child.communicate()


def atomic_json(path, row):
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as tmp:
        tmp.write(json.dumps(row, indent=2).encode()+b"\n")
        tmp.flush()
        os.fsync(tmp.fileno())
    os.replace(tmp.name, path)


def measure(opt, probe, variant, sandbox, display, identity, pair):
    sys.path.insert(0, str(LAB/"engine"))
    from test_overdub import CONFIG
    with tempfile.TemporaryDirectory() as work:
        profile = Path(work)
        (profile/"run").mkdir(mode=0o700)
        conf = profile/".config/pipewire/pipewire.conf.d"
        conf.mkdir(parents=True)
        (conf/"fixture.conf").write_text(CONFIG.replace("QUANTUM", str(opt.block)))
        wrappers = probe/"wrappers"
        (wrappers/"dawlab.toml").write_text('["*"]\n' + ('group="bench"\n' if variant == "grouped" else ""))
        cmd = sandbox(opt, probe, profile, wrappers)
        cmd.extend(["--setenv", "DISPLAY", ":3", "--setenv", "LAB_PAIRED", "1", "--setenv", "DAWLAB_HOST_LIVE", "1",
                    "--setenv", "PIPEWIRE_LATENCY", f"{opt.block}/48000"])
        gui = opt.gui and variant != "native"
        if gui:
            cmd.extend(["--setenv", "LAB_GUI_FOUR", "1"])
        if opt.record_flag:
            cmd.extend(["--setenv", "LAB_RECORD_FLAG", "1"])
        cmd.extend(["--chdir", "/probe", "--", "dbus-run-session", "--", "bash",
                    "-ec", display + SCRIPT, "pair", variant])
        started = time.time_ns()
        result = timed_run(cmd, 100+2*opt.cycles*opt.block/48000, opt.stop_file)
        ended = time.time_ns()
        if result.returncode:
            for line in result.stderr.splitlines():
                if line.startswith("PAIR_FAILURE ") and opt.results:
                    failure = json.loads(line.removeprefix("PAIR_FAILURE "))
                    failure.update(identity=identity, pair=pair, backend=variant, gui=gui,
                                   started_unix_ns=started, ended_unix_ns=ended, valid=False)
                    atomic_json(opt.results/f"rejected-{started}.json", failure)
            raise RuntimeError(result.stderr[-4000:])
        row, = [json.loads(line) for line in result.stdout.splitlines() if line.startswith("{")]
        evidence, = [json.loads(line[11:]) for line in result.stderr.splitlines() if line.startswith("ACTIVE_DSP ")]
        visible, ticks = re.findall(r"LAB_CLICK_GROUP visible=(\d+) ticks=(\d+) chunks=4", result.stderr)[0]
        if bool(row["gui"]) != gui or int(visible) != 4*gui or (gui and not int(ticks)):
            raise ValueError("editor evidence missing")
        row.update(evidence, backend=variant, editor_ticks=int(ticks), started_unix_ns=started, ended_unix_ns=ended)
        return row


def verify(row, variant, opt, identity, control, *, rejected=False):
    missing = 0
    if rejected:
        losses = row["missing_exchanges_by_slot"]
        if (row["valid"] is not False or variant == "native" or row["pcm_sha256"] is not None
                or len(losses) != 4 or any(not 0 <= n <= opt.cycles for n in losses)
                or row["reason"] not in ("pcm_mismatch", "missing_copies")
                or (not row["mismatches"] and not sum(losses))
                or row["reference_pcm_sha256"] != control["pcm_sha256"]):
            raise ValueError("invalid rejected arm")
        missing = 4*sum(losses)
    elif row.get("valid", True) is not True:
        raise ValueError("cannot count a rejected arm as valid")
    if row["schema"] == 3:
        late, skipped = row["late_replies"], row["skipped_calls"]
        if (row["record_flag"] is not getattr(opt, "record_flag", False)
                or len(row["max_call_ns_by_slot"]) != 4
                or any(type(n) is not int or n < 0 for n in row["max_call_ns_by_slot"])):
            raise ValueError("invalid transport or per-slot timings")
        if variant == "native":
            if late is not None or skipped is not None:
                raise ValueError("native control cannot have bridge counters")
        elif (type(late) is not int or type(skipped) is not int or skipped != missing//4
              or not 0 <= late <= 4*opt.cycles-skipped):
            raise ValueError("DSP telemetry disagrees with per-instance copies")
    elif row["schema"] != 2 or "record_flag" in identity:
        raise ValueError("unknown or downgraded fixture")
    if (row["instances"] != 4 or row["warmup"] != (48000+opt.block-1)//opt.block
            or row["seconds"] != opt.cycles * opt.block / 48000 or row["elapsed_ns"] <= 0
            or row["started_unix_ns"] >= row["ended_unix_ns"]
            or row["elapsed_ns"] + 2*opt.block*1e9/48000 < row["seconds"]*0.99e9
            or row["shm_channel_copies"] + missing != opt.cycles * (0 if variant == "native" else 16)
            or not isinstance(row["xruns"], int) or row["xruns"] < 0
            or row["deadline_misses"] is None or not 0 <= row["deadline_misses"] <= opt.cycles):
        raise ValueError("incomplete JACK cycle, deadline or copy evidence")
    for field in ("processing_ns", "finish_ns"):
        stats = row[field]
        if not (0 <= stats["p50"] <= stats["p99"] <= stats["p999"] <= stats["max"]):
            raise ValueError("invalid timing data")
    if (row["identity"] != identity or row["backend"] != variant or row["cycles"] != opt.cycles
            or row["block_size"] != opt.block or row["sample_rate"] != 48000
            or row["gui"] != (opt.gui and variant != "native") or row["latency_samples"] != 0
            or row["scheduler_before"] != row["scheduler_after"]):
        raise ValueError("changed fixture or invalid checkpoint, choose a fresh --results directory")
    keys = ("input_sha256", "levels") if rejected else ("input_sha256", "levels", "pcm_sha256")
    if control and any(row[k] != control[k] for k in keys):
        raise ValueError("native/bridge mismatch")
    workers = row["active_dsp"]
    if (len(workers) != (0 if variant == "native" else 4)
            or len(set(t["pid"] for t in workers)) != {"isolated": 4, "grouped": 1, "native": 0}[variant]
            or any(t["module"] != "dawlab-wine.exe.so" for t in workers)):
        raise ValueError(f"wrong live topology: {workers}")


def run(opt, sandbox, display):
    if opt.results:
        opt.results.mkdir(mode=0o700, parents=True, exist_ok=True)
    if opt.stop_file and opt.stop_file.exists():
        return
    with tempfile.TemporaryDirectory() as work:
        probe = Path(work)
        compile_fixture(probe)
        wrappers = probe/"wrappers"
        wrappers.mkdir()
        host = opt.gpui.resolve()/"host"
        for name in ("Click", "Trim"):
            (wrappers/(name+".dll")).symlink_to("/profile/wine/drive_c/VstPlugins/"+name+".dll")
            shutil.copyfile(host/"dawlab-host-vst2.so", wrappers/(name+".so"))
        wine = opt.wine or opt.gpui.resolve().parent/"DAW-Lab-Linux-67/runtime/wine"
        files = [probe/name for name in ("Click.dll", "Trim.dll", "ProbeNative.so", "paired", "observe.py")]
        files += [host/name for name in ("dawlab-host-vst2.so", "dawlab-vst2.so", "dawlab-wine.exe", "dawlab-wine.exe.so")]
        files += [wine/"bin/wine", wine/"bin/wineserver", HERE/"benchmark.py", HERE/"paired.py",
                  LAB/"engine/test_overdub.py", opt.xbin/"Xvfb"]
        identity = dict(files={p.name: digest(p) for p in files}, normal=opt.normal,
                        rtkit=opt.rtkit, record_flag=opt.record_flag)
        control = None
        new = 0
        previous_end = 0
        kept_loss = False
        keep = getattr(opt, "record_rejections", False)
        for pair, variant in [(0, "native"), *schedule(opt.pairs)]:
            if opt.stop_file and opt.stop_file.exists():
                break
            view = "control" if variant == "native" else ("open" if opt.gui else "closed")
            name = f"{opt.block}-{view}-{pair:02d}-{variant}.json"
            path = opt.results/name if opt.results else None
            negative = path.with_name("rejected-"+name) if path else None
            rejected = bool(negative and negative.exists())
            if rejected and (not keep or path.exists()):
                raise ValueError(f"{name} has a rejected measurement, choose a fresh directory")
            if rejected or (path and path.exists()):
                row = json.loads((negative if rejected else path).read_bytes())
                if row["pair"] != pair:
                    raise ValueError("wrong checkpoint number")
                verify(row, variant, opt, identity, control, rejected=rejected)
            else:
                if opt.limit and new >= opt.limit:
                    break
                row = measure(opt, probe, variant, sandbox, display, identity, pair)
                row.update(identity=identity, pair=pair)
                rejected = not row["valid"]
                if rejected and (not keep or variant == "native"):
                    if path:
                        atomic_json(opt.results/f"rejected-{row['started_unix_ns']}.json", row)
                    raise RuntimeError(f"PAIR_FAILURE {row['reason']}")
                verify(row, variant, opt, identity, control, rejected=rejected)
                if path:
                    atomic_json(negative if rejected else path, row)
                print(json.dumps(row), flush=True)
                new += int(bool(pair))
                kept_loss |= rejected
            if variant == "native":
                control = row
            elif row["started_unix_ns"] < previous_end:
                raise ValueError("non-sequential or out-of-order checkpoint")
            else:
                previous_end = row["ended_unix_ns"]
        if kept_loss:
            print("PAIR_FAILURE: measurements retained, rejected arms excluded from valid pairs", file=sys.stderr)
            raise SystemExit(3)
