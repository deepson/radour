#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Read LAB_VST2_RT lines on stdin. Keep different bridge instances separate."""
import errno
import json
import sys

MARK = "LAB_VST2_RT "
POLICIES = {0: "OTHER", 1: "FIFO", 2: "RR", 3: "BATCH", 5: "IDLE", 6: "DEADLINE", 7: "EXT"}


def check(condition):
    if not condition:
        raise ValueError("invalid VST2 priority report")


def number(value):
    check(type(value) is int and 0 <= value < 2 ** 64)
    return value


def policy(values):
    kind, priority, error = values
    check(type(kind) is int and type(priority) is int and kind >= -1 and priority >= -1)
    if number(error):
        check(priority == -1)
        return "unknown/" + errno.errorcode.get(error, str(error))
    check(kind >= 0 and priority >= 0)
    return f"{POLICIES.get(kind, kind)}/{priority}"


def explain(lines):
    observed = 0
    for line in lines:
        if MARK not in line:
            continue
        row = json.loads(line.partition(MARK)[2])
        check(row["schema"] == 1 and row["role"] == "winelib_vst2_audio")
        observed += 1
        yield f"#{observed} Winelib VST2 audio, blocks={number(row['blocks'])}"
        for name in ("startup", "sync"):
            group = row[name]
            attempts, failures, lost = (number(group[key]) for key in ("attempts", "failures", "overflow"))
            check(failures <= attempts and lost <= attempts)
            check(name != "startup" or attempts <= 1)
            check(name != "sync" or attempts <= row["blocks"])
            yield f"  {name} attempts={attempts} failures={failures} overflow={lost}"
            count = failed = 0
            for event in group["outcomes"]:
                n, target, error = (number(event[key]) for key in ("count", "requested", "errno"))
                check(n and type(event["success"]) is bool and event["success"] == (error == 0))
                count += n
                before, after = policy(event["before"]), policy(event["after"])
                if error:
                    result = "refused/" + errno.errorcode.get(error, str(error))
                    failed += n
                elif event["after"][2]:
                    result = "accepted/unverified"
                elif event["after"][:2] != [1, target]:
                    result = "accepted/mismatch"
                elif event["before"] == event["after"]:
                    result = "accepted/already-set"
                else:
                    result = "accepted/observed"
                yield f"    x{n} FIFO/{target} {before} -> {after} {result}"
            check(count + lost == attempts and failed <= failures <= failed + lost)
    check(observed > 0)


if __name__ == "__main__":
    try:
        for record in explain(sys.stdin):
            print(record)
    except (ValueError, KeyError, TypeError, IndexError):
        sys.exit("Missing, malformed or inconsistent LAB_VST2_RT report")
