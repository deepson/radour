# SPDX-License-Identifier: GPL-3.0-or-later
"""Measure the live DSP threads before fixture teardown, outside the timer."""
import json
import os
from pathlib import Path
import sys

if os.environ.get("LAB_PROBE") != "sandbox" or Path.cwd() != Path("/probe"):
    raise SystemExit("fixture namespace required")
mine = os.readlink("/proc/self/ns/mnt")
workers = []
active = []
pss = {}
for mnt in Path("/proc").glob("[0-9]*/ns/mnt"):
    try:
        # Even with RTKit enabled, inspect only this test's mount namespace.
        if os.readlink(mnt) != mine:
            continue
        pid = mnt.parents[1]
        maps = (pid/"maps").read_text(errors="replace")
        for host in ("dawlab-wine.exe.so", "yabridge-host.exe.so"):
            if "/" + host not in maps:
                continue
            for thread in (pid/"task").iterdir():
                if (thread/"comm").read_text(errors="replace").strip() != "audio":
                    continue
                tid = int(thread.name)
                active.append(dict(module=host, pid=int(pid.name), tid=tid,
                                   policy=os.sched_getscheduler(tid) & ~os.SCHED_RESET_ON_FORK,
                                   priority=os.sched_getparam(tid).sched_priority))
                if pid.name not in pss:
                    try:
                        stats = (pid/"smaps_rollup").read_text().splitlines()
                        pss[pid.name] = next(int(s.split()[1]) for s in stats if s.startswith("Pss:"))
                    except (OSError, StopIteration):
                        pss[pid.name] = None
                workers.append([host, os.sched_getscheduler(tid) & ~os.SCHED_RESET_ON_FORK,
                                os.sched_getparam(tid).sched_priority])
    except (FileNotFoundError, ProcessLookupError, PermissionError):
        continue
if os.environ.get("LAB_PAIRED"):
    total = sum(pss.values()) if pss and None not in pss.values() else None
    print("ACTIVE_DSP", json.dumps(dict(active_dsp=active, pss_kib=total, pss_by_pid=pss)), file=sys.stderr)
else:
    print("ACTIVE_DSP", json.dumps(workers), file=sys.stderr)
