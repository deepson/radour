#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Read DSP startup records. Optionally compare to one later, read-only snapshot."""
import argparse
from collections import Counter
import errno
import json
import os
from pathlib import Path
import re
import time

from report import scheduler, scheduling_key

PREFIX = "DAW Lab DSP "
BASE = "tid source policy priority".split()
EXTRA = "pid request fifo fifo_errno kit kit_errno bus_error policy_errno priority_errno boot_ns unix_ns".split()
WORDS = {"source", "request", "fifo", "kit", "bus_error"}
MODULE = "dawlab-wine.exe.so"


def parse(line):
    if PREFIX not in line:
        return None
    parts = line.partition(PREFIX)[2].split()
    keys = BASE if len(parts) == len(BASE) else BASE+EXTRA
    row = {}
    for key, part in zip(keys, parts, strict=True):
        field, _, value = part.partition("=")
        if field != key or not re.fullmatch(r"[a-z_]{1,32}" if key in WORDS else r"-?[0-9]{1,19}", value):
            raise ValueError("Invalid DSP startup record")
        row[field] = value if key in WORDS else int(value)
    if row["tid"] <= 0 or row.get("pid", 1) <= 0:
        raise ValueError("Invalid thread identity")
    return row


def measured(data):
    if data is None:
        return None
    sample = scheduler(data)
    valid = scheduling_key(sample) is not None
    sample["rt"] = sample["policy"] in (os.SCHED_FIFO, os.SCHED_RR) if valid else None
    return sample


def request_status(row, started):
    if "request" not in row:
        return "legacy"
    if row["request"] == "normal":
        return "disabled"
    if row["source"] == "inherited":
        return "inherited"
    if row["source"] in ("fifo", "rtkit"):
        return "granted" if started["rt"] else "unconfirmed"
    # Report the final failure separately from the FIFO attempt. A failed
    # FIFO request alone does not mean RTKit denied the fallback.
    code = row["kit_errno"]
    if row["bus_error"] == "denied" or code in (errno.EPERM, errno.EACCES):
        return "denied"
    if row["bus_error"] == "timeout" or code == errno.ETIMEDOUT:
        return "timeout"
    if row["bus_error"] == "unavailable" or row["kit"] == "open_bus":
        return "unavailable"
    if row["kit"] in ("invalid_limits", "zero_rttime"):
        return "limited"
    return "failed"


def task_start(task):
    if task.stat().st_uid != os.getuid():
        return None
    if not re.fullmatch(r"audio(?:-[0-9]+)?", (task/"comm").read_text().strip()):
        return None
    with (task/"maps").open("rb") as maps:
        if not any(line.rstrip().endswith(b"/"+MODULE.encode()) for line in maps):
            return None
    # /proc/<pid>/task/<tid>/stat, field 22 after the parenthesized comm.
    return int((task/"stat").read_text().rsplit(")", 1)[1].split()[19])


def live(row):
    """Only sample the named DSP thread of the current user, never scan /proc."""
    pid, tid, boot = row["pid"], row["tid"], row["boot_ns"]
    if min(pid, tid, boot) <= 0 or boot > time.clock_gettime_ns(time.CLOCK_BOOTTIME):
        return None
    task = Path("/proc")/str(pid)/"task"/str(tid)
    try:
        start = task_start(task)
        if start is None or start*1_000_000_000 > boot*os.sysconf("SC_CLK_TCK"):
            return None  # old log, later thread with a reused TID
        policy = os.sched_getscheduler(tid)
        priority = os.sched_getparam(tid).sched_priority
        if start != task_start(task) or os.sched_getscheduler(tid) != policy:
            return None
        return dict(policy=policy & ~os.SCHED_RESET_ON_FORK, priority=priority)
    except (OSError, ValueError, IndexError, OverflowError):
        return None  # gone, unreadable or ambiguous is not SCHED_OTHER


def compare(rows, *, checkpoint=None, now=False):
    """Match unique PID/TID observations from one run, never by ordinal or slot."""
    def key(r):
        return r.get("pid"), r["tid"]

    def in_run(r):
        if checkpoint is None:
            return now
        # A fresh PID namespace can reuse *both* IDs in another arm.
        return (0 < checkpoint.get("started_unix_ns", 0) <= r.get("unix_ns", 0)
                <= checkpoint.get("ended_unix_ns", 0))

    starts = Counter(key(r) for r in rows if in_run(r))
    active = checkpoint.get("active_dsp") if checkpoint else None
    observations = [w for w in active or [] if isinstance(w, dict) and w.get("module") == MODULE
                    and type(w.get("tid")) is int and type(w.get("pid")) is int]
    matches = Counter(map(key, observations))
    snapshots = {key(w): w for w in observations}
    for row in rows:
        first = measured(row)
        last = None
        if "pid" in row and in_run(row) and starts[key(row)] == 1:
            if now:
                last = measured(live(row))
            elif matches[key(row)] == 1:
                last = measured(snapshots[key(row)])
        change = "unknown"
        if last and first["rt"] is not None and last["rt"] is not None:
            if first["rt"]:
                change = "retained" if last["rt"] else "lost"
            else:
                change = "gained" if last["rt"] else "ordinary"
        yield dict(row, status=request_status(row, first), startup=first, observed=last, change=change)


def describe(record):
    def policy(p):
        if not p or p["rt"] is None:
            return "не измерено"
        return f'{p["name"]}/{p["priority"]}'

    def stage(k):
        code = record.get(k+"_errno", 0)
        return record.get(k, "?") + ("/"+errno.errorcode.get(code, str(code)) if code else "")

    status = {"disabled": "повышение отключено", "legacy": "старый журнал без причины",
              "denied": "отказ в доступе", "timeout": "тайм-аут", "unavailable": "служба недоступна",
              "limited": "ограничение RT", "failed": "ошибка запроса", "inherited": "унаследовано",
              "granted": "получен RT", "unconfirmed": "запрос принят, RT не подтверждён"}
    change = {"unknown": "нет сравнения", "lost": "RT утрачен", "retained": "RT на обоих снимках",
              "gained": "появился RT", "ordinary": "без RT"}
    errors = "".join(f' · {k} {errno.errorcode.get(record[k],record[k])}'
                     for k in ("policy_errno", "priority_errno") if record.get(k))
    return (f'{record.get("pid", "?")}/{record["tid"]} · {status[record["status"]]} · '
            f'FIFO {stage("fifo")} · RTKit {stage("kit")} · '
            f'{policy(record["startup"])}{errors} → {policy(record["observed"])} · {change[record["change"]]}')


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("log", type=Path, help="startup log for one run only")
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--now", action="store_true", help="read the current user's logged DSP threads")
    group.add_argument("--checkpoint", type=Path, help="one raw paired arm from the same run")
    parser.add_argument("--json", action="store_true")
    args = parser.parse_args()
    try:
        with args.log.open(errors="replace") as log:
            rows = [r for line in log if (r := parse(line)) is not None]
    except (OSError, ValueError):
        parser.error("не удалось прочитать журнал или запись DSP неполна")
    if not rows:
        parser.error("нет стартовых записей DSP")
    try:
        checkpoint = json.loads(args.checkpoint.read_bytes()) if args.checkpoint else None
        if args.checkpoint and not isinstance(checkpoint, dict):
            parser.error("нужен JSON одного запуска")
        output = list(compare(rows, checkpoint=checkpoint, now=args.now))
    except (OSError, ValueError, TypeError):
        parser.error("не удалось прочитать снимок DSP")
    print(json.dumps(output, indent=2) if args.json else "\n".join(map(describe, output)))
