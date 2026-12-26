#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Read-only Linux sampling of explicitly named, same-UID plugin workers."""
import argparse
from contextlib import ExitStack, contextmanager
import errno
import json
import os
import re
import select
import sys
import time

POLICIES = {0: "OTHER", 1: "FIFO", 2: "RR", 3: "BATCH", 5: "IDLE", 6: "DEADLINE", 7: "EXT"}
DIRECTORY = os.O_DIRECTORY | os.O_RDONLY | os.O_NOFOLLOW
MAX_THREADS = 4096
LABEL = r"[A-Za-z0-9][A-Za-z0-9_-]{0,47}"


class Unavailable(Exception):
    """Only fixed reason codes, never raw procfs data or OS error strings."""


def parse_targets(worker_args, slot_args):
    workers, slots, pids = {}, {}, set()
    if not 1 <= len(worker_args) <= 64 or not 1 <= len(slot_args) <= 4096:
        raise ValueError
    for arg in worker_args:
        m = re.fullmatch(rf"({LABEL})=([1-9][0-9]{{0,9}})(?:@([0-9]{{1,20}}))?", arg)
        if not m or m[1] in workers:
            raise ValueError
        pid = int(m[2])
        if pid > 2**31 - 1 or pid in pids:
            raise ValueError
        pids.add(pid)
        workers[m[1]] = (pid, int(m[3]) if m[3] else None)
    for arg in slot_args:
        m = re.fullmatch(rf"({LABEL})=({LABEL})", arg)
        if not m or m[1] in slots or m[2] not in workers:
            raise ValueError
        slots[m[1]] = m[2]
    if set(slots.values()) != workers.keys():
        raise ValueError
    return workers, slots


@contextmanager
def directory(name, parent=None):
    fd = os.open(name, DIRECTORY, dir_fd=parent)
    try:
        yield fd
    finally:
        os.close(fd)


def read(fd, name):
    with os.fdopen(os.open(name, os.O_RDONLY | os.O_NOFOLLOW, dir_fd=fd), "rb") as stream:
        return stream.read(65536)


def stat(fd, pid):
    # comm may contain ')' and newlines. Discard it before indexing from field 3.
    raw = read(fd, "stat")
    left, sep, right = raw.rpartition(b") ")
    if not sep or not left.startswith(str(pid).encode() + b" ("):
        raise Unavailable("invalid_stat")
    fields = right.split()
    if fields[0] in (b"Z", b"X", b"x"):
        raise Unavailable("exited")
    start = int(fields[22 - 3])
    user, system = int(fields[14 - 3]), int(fields[15 - 3])
    if min(start, user, system) < 0:
        raise Unavailable("invalid_stat")
    policy = int(fields[41 - 3])
    schedule = (policy, int(fields[40 - 3]), int(fields[19 - 3]))
    return start, user + system, schedule


def status(fd, pid, tid):
    wanted = {b"Uid", b"Tgid", b"Pid", b"voluntary_ctxt_switches", b"nonvoluntary_ctxt_switches"}
    data = {}
    for line in read(fd, "status").splitlines():
        key, _, value = line.partition(b":")
        if key in wanted:
            if key in data:
                raise Unavailable("invalid_status")
            data[key] = value
    if data[b"Uid"].split() != [str(os.getuid()).encode()] * 4:
        raise Unavailable("not_owned")
    if int(data[b"Tgid"]) != pid or int(data[b"Pid"]) != tid:
        raise Unavailable("wrong_thread_group")
    switches = int(data[b"voluntary_ctxt_switches"]), int(data[b"nonvoluntary_ctxt_switches"])
    if min(switches) < 0:
        raise Unavailable("invalid_status")
    return switches


def pss(fd):
    for line in read(fd, "smaps_rollup").splitlines():
        if line.startswith(b"Pss:"):
            _, amount, unit = line.split()
            if unit == b"kB" and amount.isdigit():
                return int(amount)
    raise Unavailable("missing_pss")


def threads(fd, pid):
    result = {}
    with directory("task", fd) as task:
        # Only this worker's own task directory is enumerated.
        for name in os.listdir(task):
            if not name.isascii() or not name.isdecimal():
                raise Unavailable("invalid_tid")
            if len(result) >= MAX_THREADS:
                raise Unavailable("thread_limit")
            tid = int(name)
            try:
                with directory(name, task) as thread:
                    start, _, schedule = stat(thread, tid)
                    switches = status(thread, pid, tid)
            except (FileNotFoundError, ProcessLookupError):
                raise Unavailable("thread_exited") from None
            result[tid, start] = (schedule, switches)
    if not result:
        raise Unavailable("no_threads")
    return result


def error_code(exc):
    if isinstance(exc, Unavailable):
        return exc.args[0]
    if isinstance(exc, PermissionError):
        return "denied"
    if isinstance(exc, OSError):
        return "exited" if exc.errno in (errno.ENOENT, errno.ESRCH) else "proc_unavailable"
    return "invalid_counter"


class Worker:
    def __init__(self, pid, start, stack):
        self.pid = pid
        self.start = start
        self.previous = {}
        self.seen = {}
        self.stopped = False
        self.errors = set()
        self.samples = 0
        self.pss_peak = None
        self.cpu_ticks = 0
        self.poll = select.poll()
        try:
            # Never reopen the numeric PID after attachment, even on a short read.
            pidfd = os.pidfd_open(pid)
            stack.callback(os.close, pidfd)
            self.poll.register(pidfd, select.POLLIN)
            self.fd = stack.enter_context(directory(f"/proc/{pid}"))
            self.check()
        except (OSError, Unavailable) as exc:
            self.stop(error_code(exc))

    def stop(self, code):
        self.errors.add(code)
        self.stopped = True

    def check(self):
        if self.poll.poll(0):
            raise Unavailable("exited")
        if os.fstat(self.fd).st_uid != os.getuid():
            raise Unavailable("not_owned")

    def snapshot(self):
        self.check()
        start, ticks, _ = stat(self.fd, self.pid)
        if self.start is not None and start != self.start:
            raise Unavailable("pid_reused")
        self.start = start
        status(self.fd, self.pid, self.pid)
        rows = threads(self.fd, self.pid)
        try:
            memory = pss(self.fd)
        except (OSError, Unavailable):
            memory = None
        self.check()
        after, _, _ = stat(self.fd, self.pid)
        if after != start:
            raise Unavailable("pid_reused")
        status(self.fd, self.pid, self.pid)
        self.check()
        return ticks, memory, rows

    def sample(self):
        if self.stopped:
            return None
        try:
            ticks, memory, rows = self.snapshot()
        except (OSError, Unavailable, ValueError, KeyError, IndexError) as exc:
            self.stop("exited" if self.poll.poll(0) else error_code(exc))
            return None
        if self.samples and ticks < self.last_cpu:
            self.stop("cpu_reset")
            return None
        if len(self.seen.keys() | rows.keys()) > MAX_THREADS:
            self.stop("thread_limit")
            return None
        if self.samples:
            if self.previous.keys() != rows.keys():
                self.errors.add("thread_churn")
            self.cpu_ticks += ticks - self.last_cpu
        if memory is None:
            self.errors.add("pss_unavailable")
        else:
            self.pss_peak = max(self.pss_peak or 0, memory)
        for key in sorted(rows):
            schedule, counters = rows[key]
            if key not in self.seen:
                self.seen[key] = dict(thread=len(self.seen) + 1, schedules={}, voluntary=0, involuntary=0)
            item = self.seen[key]
            history = item["schedules"]
            history[schedule] = history.get(schedule, 0) + 1
            if key in self.previous:
                before = self.previous[key][1]
                if any(a < b for a, b in zip(counters, before)):
                    self.errors.add("switch_reset")
                else:
                    item["voluntary"] += counters[0] - before[0]
                    item["involuntary"] += counters[1] - before[1]
        self.last_cpu = ticks
        self.previous = rows
        self.samples += 1
        return memory

    def report(self):
        rows = []
        for thread in self.seen.values():
            schedules = [
                dict(policy=POLICIES.get(policy, "UNKNOWN"), policy_id=policy,
                     rt_priority=priority, nice=nice, samples=n)
                for (policy, priority, nice), n in thread["schedules"].items()
            ]
            rows.append(dict(thread, schedules=schedules))
        return dict(samples=self.samples, errors=sorted(self.errors), threads=rows,
                    cpu_ticks=self.cpu_ticks if self.samples >= 2 else None,
                    pss_peak_kib=self.pss_peak,
                    voluntary=sum(r["voluntary"] for r in rows) if self.samples >= 2 else None,
                    involuntary=sum(r["involuntary"] for r in rows) if self.samples >= 2 else None)


def collect(worker_args, slot_args, samples=2, interval_ms=1000):
    if (sys.platform != "linux" or not hasattr(os, "pidfd_open") or
            not os.getuid() or os.getuid() != os.geteuid()):
        raise Unavailable("requires_unprivileged_linux_pidfd")
    if not (2 <= samples <= 10000 and 50 <= interval_ms <= 60000):
        raise ValueError
    targets, slots = parse_targets(worker_args, slot_args)
    hz = os.sysconf("SC_CLK_TCK")
    with ExitStack() as stack:
        workers = {key: Worker(*target, stack) for key, target in sorted(targets.items())}
        peak = 0
        begin = time.monotonic_ns()
        period = interval_ms * 1_000_000
        for i in range(samples):
            # Anchor to the first poll so procfs reads do not accumulate drift.
            due = begin + i * period
            if i:
                time.sleep(max(0, due - time.monotonic_ns()) / 1_000_000_000)
            values = [w.sample() for w in workers.values()]
            if time.monotonic_ns() >= due + period:
                for worker in workers.values():
                    if not worker.stopped:
                        worker.stop("sample_overrun")
            if None not in values:
                peak = max(peak, sum(values))
            if all(w.stopped for w in workers.values()):
                break
        elapsed = time.monotonic_ns() - begin
        reports = {key: w.report() for key, w in workers.items()}
    # A partial series must never become a low-cost winner in A/B comparisons.
    summary = None
    if not any(w.errors for w in workers.values()):
        summary = {k: sum(row[k] for row in reports.values())
                   for k in ("cpu_ticks", "voluntary", "involuntary")}
        summary.update(pss_peak_kib=peak, processes_peak=len(targets), resource_samples=samples)
    return dict(schema_version=1, slot_workers=slots, workers=reports, summary=summary,
                ticks_per_second=hz, elapsed_ns=elapsed, requested_samples=samples,
                interval_ms=interval_ms)


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--worker", action="append", required=True, metavar="NAME=PID[@START_TICKS]")
    parser.add_argument("--slot", action="append", required=True, metavar="SLOT=NAME")
    parser.add_argument("--samples", type=int, default=2)
    parser.add_argument("--interval-ms", type=int, default=1000)
    args = parser.parse_args()
    try:
        report = collect(args.worker, args.slot, args.samples, args.interval_ms)
    except ValueError:
        parser.error("invalid sample settings or worker/slot mapping")
    except Unavailable as exc:
        parser.error(str(exc))
    print(json.dumps(report, sort_keys=True))
    return 0 if report["summary"] is not None else 1


if __name__ == "__main__":
    sys.exit(main())
