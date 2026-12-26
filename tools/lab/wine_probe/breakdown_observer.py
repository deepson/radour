#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Three private /proc snapshots at barriers. Never emit a PID, TID, comm or map."""
from collections import Counter
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import time

COMMANDS = {"native": ["/probe/host"], "isolated": ["/probe/host"], "shared": ["/probe/host"],
            "direct": ["/runtime/wine/bin/wine", r"Z:\probe\Direct.exe"]}
ROLES = ("loader", "direct", "bridge", "wineserver", "wine_client", "display")
LABELS = ("primary", "audio_hint", "rpc_hint", "win32_hint", "stdio_hint", "other")
LENGTH = 16 + 16 + 17 * 2 * 128 * 4 + (256 + 8192) * 8


def role(pid, child_pid, mode):
    if pid.name == str(child_pid):
        return "direct" if mode == "direct" else "loader"
    with (pid / "maps").open("rb") as f:
        paths = {fields[5] for line in f if len(fields := line.rstrip().split(None, 5)) == 6}
    if b"/runtime/yabridge/yabridge-host.exe.so" in paths:
        return "bridge"
    if b"/probe/Direct.exe" in paths and mode == "direct":
        return "direct"
    if b"/runtime/wine/bin/wineserver" in paths:
        return "wineserver"
    if b"/xvfb" in paths:
        return "display"
    if any(p.startswith(b"/runtime/wine/") and p.endswith((b"/ntdll.so", b"/ntdll.dll")) for p in paths):
        return "wine_client"
    return None


def label(name, primary):
    if primary:
        return "primary"
    lower = name.lower()
    if re.fullmatch(rb"audio(-[0-9]{1,6})?", lower):
        return "audio_hint"
    if lower in (b"rpc", b"host-callbacks", b"adhoc-acceptor", b"group-connect"):
        return "rpc_hint"
    if lower == b"win32":
        return "win32_hint"
    if lower == b"wine-stdio":
        return "stdio_hint"
    return "other"


def fields(task, primary):
    raw = (task / "stat").read_bytes()
    prefix, data = raw.rsplit(b") ", 1)
    name = prefix.split(b"(", 1)[1]
    row = data.split()
    # Fields 14, 15, 19, 22, 40, 41. The first field following comm is 3.
    state = int(row[38]), int(row[37]), int(row[16])
    start = int(row[19])
    ticks = int(row[11]), int(row[12])
    try:
        sched = tuple(map(int, (task / "schedstat").read_bytes().split()))
        if len(sched) != 3 or min(sched) < 0:
            sched = None
    except (OSError, ValueError):
        sched = None
    return start, label(name, primary), state, ticks, sched


def snapshot(proc, child_pid, mode):
    tasks, roles, missed = {}, Counter(), 0
    before = time.monotonic_ns()
    for pid in proc.iterdir():
        if not pid.name.isdecimal():
            continue
        try:
            kind = role(pid, child_pid, mode)
            if kind is None:
                continue
            roles[kind] += 1
            children = [t for t in (pid / "task").iterdir() if t.name.isdecimal()]
            missed += int(not children)
            for tid in children:
                try:
                    start, hint, state, ticks, sched = fields(tid, pid.name == tid.name)
                    tasks[pid.name, tid.name, start] = (kind, hint, state, ticks, sched)
                except (OSError, ValueError, IndexError):
                    missed += 1
        except OSError:
            missed += 1
    return tasks, dict(roles), missed, time.monotonic_ns() - before


def public_snapshot(s):
    tasks, roles, missed, duration = s
    counts = Counter(v[:3] for v in tasks.values())
    return {"processes": roles, "missed": missed, "scan_ns": duration,
            "policies": [[r, hint, *state, count] for (r, hint, state), count in sorted(counts.items())]}


def difference(a, b):
    left, right = a[0], b[0]
    totals = {}
    changed = 0
    for key in left.keys() & right.keys():
        r, hint, state, ticks, sched = left[key]
        rr, hh, ss, tt, sc = right[key]
        if (r, hint, state) != (rr, hh, ss) or any(t < p for t, p in zip(tt, ticks)):
            changed += 1
            continue
        row = totals.setdefault((r, hint), [0, 0, 0, 0, 0, 0, 0])
        row[0] += 1
        row[1] += tt[0] - ticks[0]
        row[2] += tt[1] - ticks[1]
        if sched is not None and sc is not None and all(x >= y for x, y in zip(sc, sched)):
            row[3] += 1
            for i in range(3):
                row[4+i] += sc[i] - sched[i]
    return {"appeared": len(right.keys() - left.keys()), "disappeared": len(left.keys() - right.keys()),
            "changed": changed, "groups": [[*key, *row] for key, row in sorted(totals.items())]}


def observe(child, mode, proc):
    samples = []
    for marker in (b"L", b"W", b"D"):
        if child.stdout.read(1) != marker:
            raise ValueError("incorrect barrier")
        samples.append(snapshot(proc, child.pid, mode))
        child.stdin.write(b"!")
        child.stdin.flush()
    payload = child.stdout.read(LENGTH)
    if len(payload) != LENGTH or child.wait() != 0:
        raise ValueError("incomplete host response")
    public = {"schema": 1, "mode": mode, "tick_hz": os.sysconf("SC_CLK_TCK"),
              "phases": [public_snapshot(s) for s in samples],
              "warmup": difference(*samples[:2]), "work": difference(*samples[1:])}
    return payload, public


def main():
    if (str(Path(__file__)) != "/probe/breakdown.py" or Path.cwd() != Path("/probe") or
            os.getenv("HOME") != "/profile" or os.getenv("LAB_PROBE") != "sandbox" or
            os.getenv("WINEPREFIX") != "/profile/wine" or len(sys.argv) != 2):
        raise ValueError("private probe environment required")
    mode = sys.argv[1]
    if mode != "native" and not Path("/profile/wine/system.reg").is_file():
        raise ValueError("uninitialized private Wine prefix")
    log = Path("/tmp/host.log")
    with log.open("xb") as err:
        child = subprocess.Popen(COMMANDS[mode], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=err)
        try:
            payload, data = observe(child, mode, Path("/proc"))
        finally:
            if child.poll() is None:
                child.kill()
                child.wait()
            sys.stderr.buffer.write(log.read_bytes() + b"\n")
    sys.stdout.buffer.write(payload + json.dumps(data, separators=(",", ":")).encode() + b"\n")


if __name__ == "__main__":
    main()
