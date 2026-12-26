#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Observe the benchmark interval from inside the private bwrap PID namespace."""
from collections import Counter
import json
import os
from pathlib import Path
import subprocess
import sys
import time

MODULE = "/runtime/yabridge/yabridge-host.exe.so"
POLICIES = {0: "OTHER", 1: "FIFO", 2: "RR", 3: "BATCH", 5: "IDLE", 6: "DEADLINE", 7: "EXT"}


def mapped_host(pid):
    with (pid / "maps").open("rb") as stream:
        return any(row.rstrip().endswith(b" " + MODULE.encode()) for row in stream)


def policy(data):
    # Linux task stat fields 19 (nice), 40 (rt_priority), 41 (policy).
    # comm is parenthesized and can itself contain whitespace and ')' bytes.
    fields = data.rsplit(b") ", 1)[1].split()
    raw, priority, nice = (int(fields[index]) for index in (38, 37, 16))
    if not (0 <= raw < 2**31 and 0 <= priority <= 99 and -20 <= nice <= 19):
        raise ValueError("invalid task policy")
    return raw, priority, nice


def distribution(pids):
    groups = Counter()
    missed = 0
    for pid in pids:
        try:
            tasks = [p for p in (pid / "task").iterdir() if p.name.isdecimal()]
            if not tasks:
                missed += 1
            for task in tasks:
                try:
                    groups[policy((task / "stat").read_bytes())] += 1
                except (OSError, ValueError, IndexError):
                    missed += 1
        except OSError:
            missed += 1
    return {"processes": len(pids), "missed": missed,
            "groups": [{"raw_policy": raw, "policy": POLICIES.get(raw, "unknown"),
                        "priority": priority, "nice": nice, "threads": count}
                       for (raw, priority, nice), count in sorted(groups.items())]}


def snapshot(proc, loader):
    hosts = []
    skipped = 0
    for pid in proc.iterdir():
        if not pid.name.isdecimal() or pid.name == str(loader):
            continue
        try:
            if mapped_host(pid):
                hosts.append(pid)
        except OSError:
            skipped += 1
    return {"phase": "after_warmup", "unreadable_maps": skipped,
            "loader": distribution([proc / str(loader)]), "hosts": distribution(hosts)}


def sample(proc):
    """Count processes mapping the verified host, not wrappers, Wine services or threads."""
    total = hosts = inaccessible = 0
    pss_available = True
    for pid in proc.iterdir():
        if not pid.name.isdecimal():
            continue
        try:
            if not mapped_host(pid):
                continue
        except (ProcessLookupError, FileNotFoundError):
            continue
        except OSError:
            inaccessible += 1
            continue
        hosts += 1
        try:
            with (pid / "smaps_rollup").open("rb") as stream:
                total += next(int(line.split()[1]) for line in stream if line.startswith(b"Pss:"))
        except (OSError, StopIteration, ValueError):
            pss_available = False
    return {"hosts": hosts, "pss_kib": total if hosts and pss_available else None,
            "inaccessible": inaccessible}


def workload(args):
    if len(args) not in (2, 3):
        raise ValueError("unexpected workload")
    block, cycles = map(int, args[:2])
    if block not in (64, 128, 256):
        raise ValueError("unexpected block")
    if len(args) == 3:
        seconds = int(args[2])
        if not 300 <= seconds <= 600 or cycles != (48000 * seconds + block - 1) // block:
            raise ValueError("unexpected long workload")
    elif not 128 <= cycles <= 10000:
        raise ValueError("unexpected workload")
    return block, cycles


def observe(child, watch, proc, gate, collect_pss):
    """Wait for a warm-up barrier, then optionally sample during the timed window."""
    readings = []
    summary = None
    if gate is not None:
        while child.poll() is None:
            if watch.readline() == b"LAB_SNAPSHOT_READY\n":
                summary = snapshot(proc, child.pid)
                gate.write(b"ok\n")
                gate.flush()
                break
            time.sleep(.002)
    if collect_pss:
        recent = b""
        active = False
        while child.poll() is None:
            recent = recent[-64:] + watch.read()
            if b"LAB_WINDOW_END" in recent:
                break
            if b"LAB_WINDOW_BEGIN" in recent:
                active = True
            if active:
                reading = sample(proc)
                recent = recent[-64:] + watch.read()
                if b"LAB_WINDOW_END" in recent or child.poll() is not None:
                    break
                readings.append(reading)
            time.sleep(.05 if active else .01)
    # No timed polling or /proc access when the control has PSS disabled.
    return child.wait(), readings, summary


def main():
    if (str(Path(__file__)) != "/probe/observer.py" or Path.cwd() != Path("/probe") or
            os.getenv("HOME") != "/profile" or os.getenv("LAB_PROBE") != "sandbox" or
            os.getenv("WINEPREFIX") != "/profile/wine" or not Path("/profile/wine/system.reg").is_file()):
        raise RuntimeError("private probe environment required")
    block, cycles = workload(sys.argv[1:])
    path = Path("/tmp/host.log")
    collect_pss = os.getenv("LAB_NO_PSS") != "1"
    take_snapshot = os.getenv("LAB_THREAD_SNAPSHOT") == "1"
    # yabridge also opens /dev/stderr. A separate descriptor can write
    # at a different offset and hide the caller's markers from a live tail.
    interval = Path("/tmp/interval")
    interval.touch(exist_ok=False)
    gate = None
    if take_snapshot:
        fifo = "/tmp/lab-warmup"
        os.mkfifo(fifo, 0o600)
        # A private Linux FIFO allows the host to block without polling.
        gate = os.fdopen(os.open(fifo, os.O_RDWR | os.O_CLOEXEC), "wb")
    with path.open("xb") as err, interval.open("rb") as watch:
        child = subprocess.Popen(["/probe/host", "48000", str(block), "4", str(cycles)],
                                 stdin=subprocess.DEVNULL, stderr=err)
        try:
            status, readings, summary = observe(child, watch, Path("/proc"), gate, collect_pss)
        finally:
            if gate is not None:
                gate.close()
    sys.stderr.buffer.write(path.read_bytes() + b"\n" + interval.read_bytes())
    sys.stderr.buffer.flush()
    if not collect_pss:
        print("LAB_PSS_DISABLED", file=sys.stderr)
    if summary is not None:
        print("LAB_SCHEDULER " + json.dumps(summary, separators=(",", ":")), file=sys.stderr)
    print("LAB_OBSERVER " + json.dumps(readings, separators=(",", ":")), file=sys.stderr)
    return status


if __name__ == "__main__":
    sys.exit(main())
