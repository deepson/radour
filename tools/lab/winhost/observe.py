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
                workers.append([host, os.sched_getscheduler(tid) & ~os.SCHED_RESET_ON_FORK,
                                os.sched_getparam(tid).sched_priority])
    except (FileNotFoundError, ProcessLookupError, PermissionError):
        continue
print("ACTIVE_DSP", json.dumps(workers), file=sys.stderr)
