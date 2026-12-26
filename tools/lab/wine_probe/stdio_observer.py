#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""One-shot observations at the existing lab Gain barriers. Never emit path names or IDs."""
import importlib.util
import json
import os
from pathlib import Path
import re
import stat
import subprocess
import sys

OUTPUT = Path("/tmp/LabGain.out")
KEYS = ("rchar", "wchar", "syscr", "syscw")


def topology(proc, loader, hosts, target):
    """Match only the controlled hosts' stdout/stderr with the controlled loader's fd table."""
    channels, redirected, missed = set(), 0, 0
    try:
        log = target.stat()
    except OSError:
        log = None
    for host in hosts:
        for fd in ("1", "2"):
            try:
                entry = (proc / host / "fd" / fd).stat()
                if stat.S_ISFIFO(entry.st_mode):
                    channels.add((entry.st_dev, entry.st_ino))
                elif log and stat.S_ISREG(entry.st_mode) and os.path.samestat(entry, log):
                    redirected += 1
                else:
                    missed += 1
            except OSError:
                missed += 1
    matches, sockets, watchers = set(), set(), []
    base = proc / loader
    for path in (base / "fd").iterdir():
        try:
            file = path.stat()
            if stat.S_ISFIFO(file.st_mode) and (file.st_dev, file.st_ino) in channels:
                matches.add(path.name)
            elif stat.S_ISSOCK(file.st_mode):
                sockets.add(path.name)
            elif path.is_symlink() and os.readlink(path) == "anon_inode:[eventpoll]":
                data = (base / "fdinfo" / path.name).read_text()
                watchers.append(set(re.findall(r"^tfd:\s*(\d+)", data, re.M)))
        except OSError:
            missed += 1
    linked = [w for w in watchers if w & matches]
    return {"streams": 2*len(hosts), "pipes": len(channels), "redirected": redirected,
            "loader_pipe_fds": len(matches), "epoll_sets_with_pipes": len(linked),
            "watched_pipe_fds": len(set().union(*linked) & matches),
            "sets_also_watching_sockets": sum(bool(w & sockets) for w in linked), "missed": missed}


def read_io(tree):
    try:
        io = dict(line.split(": ", 1) for line in (tree / "io").read_text().splitlines())
        return tuple(int(io[key]) for key in KEYS)
    except (OSError, KeyError, ValueError):
        return None


def inspect(sample, proc, loader, target, logfile):
    hosts = {pid for (pid, tid, _), v in sample[0].items() if v[0] == "bridge"}
    result, blocked = {}, 0
    for key, row in sample[0].items():
        if row[:2] != ("loader", "stdio_hint"):
            continue
        tree = proc / key[0] / "task" / key[1]
        result[key] = read_io(tree)
        try:
            blocked += (tree / "wchan").read_bytes().strip() in (b"ep_poll", b"do_epoll_wait")
        except OSError:
            pass
    return result, {"topology": topology(proc, loader, hosts, target),
                    "stdio_tasks": len(result), "waiting_epoll_hint": blocked,
                    "stderr_bytes": logfile.stat().st_size,
                    "redirect_bytes": target.stat().st_size if target.is_file() else 0}


def io_delta(left, right):
    matched = left.keys() & right.keys()
    deltas = []
    for key in matched:
        x, y = left[key], right[key]
        if x and y and all(a <= b for a, b in zip(x, y)):
            deltas.append(tuple(b-a for a, b in zip(x, y)))
    counts = {name: sum(row[i] for row in deltas) for i, name in enumerate(KEYS)}
    return {"matched": len(matched), "readable": len(deltas), **counts}


def observe(ob, child, proc, target, logfile):
    samples, counters, info = [], [], []
    for marker in (b"L", b"W", b"D"):
        if child.stdout.read(1) != marker:
            raise ValueError("unexpected barrier")
        sample = ob.snapshot(proc, child.pid, "isolated")
        samples.append(sample)
        ios, state = inspect(sample, proc, str(child.pid), target, logfile)
        counters.append(ios)
        info.append(state)
        child.stdin.write(b"!")
        child.stdin.flush()
    payload = child.stdout.read(ob.LENGTH)
    if len(payload) != ob.LENGTH or child.wait():
        raise ValueError("invalid host response")
    public = {"schema": 1, "mode": "isolated", "tick_hz": os.sysconf("SC_CLK_TCK"),
              "phases": [ob.public_snapshot(s) for s in samples],
              "warmup": ob.difference(*samples[:2]), "work": ob.difference(*samples[1:])}
    return payload, {"observation": public, "stdio": info,
                     "warmup_io": io_delta(*counters[:2]), "work_io": io_delta(*counters[1:])}


def main():
    if (str(Path(__file__)) != "/probe/stdio.py" or Path.cwd() != Path("/probe") or
            os.getenv("HOME") != "/profile" or os.getenv("LAB_PROBE") != "sandbox" or
            os.getenv("WINEPREFIX") != "/profile/wine" or len(sys.argv) != 2 or sys.argv[1] != "isolated"
            or not Path("/profile/wine/system.reg").is_file() or OUTPUT.exists()):
        raise ValueError("requires private benchmark namespace")
    spec = importlib.util.spec_from_file_location("ob", "/probe/breakdown.py")
    ob = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(ob)
    log = Path("/tmp/host.log")
    with log.open("xb") as err:
        child = subprocess.Popen(ob.COMMANDS["isolated"], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                 stderr=err)
        try:
            payload, data = observe(ob, child, Path("/proc"), OUTPUT, log)
        finally:
            if child.poll() is None:
                child.kill()
                child.wait()
            sys.stderr.buffer.write(log.read_bytes() + b"\n")
    sys.stdout.buffer.write(payload + json.dumps(data).encode() + b"\n")


if __name__ == "__main__":
    main()
