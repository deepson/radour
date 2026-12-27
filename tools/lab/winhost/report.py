#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Audit JACK pairs and compare only runs with matching observed scheduling."""
import argparse
import json
from pathlib import Path
from statistics import median
from types import SimpleNamespace
from paired import schedule, verify


MODES = ("isolated", "grouped")
TIMES = ("p50", "p99", "p999", "max")
COUNTERS = ("deadline_misses", "xruns", "late_replies", "skipped_calls")
POLICIES = {0: "SCHED_OTHER", 1: "SCHED_FIFO", 2: "SCHED_RR", 3: "SCHED_BATCH",
            5: "SCHED_IDLE", 6: "SCHED_DEADLINE"}


def scheduler(thread):
    thread = thread or {}
    policy, priority = thread.get("policy"), thread.get("priority")
    return dict(policy=policy, name=POLICIES.get(policy), priority=priority)


def scheduling_key(thread):
    policy, priority = thread["policy"], thread["priority"]
    if (type(policy) is not int or policy not in POLICIES or type(priority) is not int
            or not (1 <= priority <= 99 if policy in (1, 2) else priority == 0)):
        return None
    return policy, priority


def observed(threads):
    keys = [scheduling_key(scheduler(t)) for t in threads]
    return None if None in keys else sorted(set(keys))


def evidence(row):
    # The observer samples Linux threads, not insert positions. Keep every
    # TID, including repeated policies and multiple threads in one process.
    workers = row.get("active_dsp")
    flag = row.get("record_flag") if row.get("schema") == 3 else None
    return dict(schema=row.get("schema"), record_flag=flag,
                transport="record_flag" if flag is True else "playback" if flag is False else "unknown",
                caller=scheduler(row.get("scheduler_before")),
                active_dsp=None if workers is None else [
                    dict(pid=w.get("pid"), tid=w.get("tid"), **scheduler(w)) for w in workers],
                cycles=row.get("cycles"), processing_ns=row.get("processing_ns"),
                finish_ns=row.get("finish_ns"), pss_kib=row.get("pss_kib"),
                mismatches=row.get("mismatches"), warmup_mismatches=row.get("warmup_mismatches"),
                missing_exchanges_by_slot=row.get("missing_exchanges_by_slot"),
                deadline_misses=row.get("deadline_misses"), xruns=row.get("xruns"),
                late_replies=row.get("late_replies") if row.get("schema") == 3 else None,
                skipped_calls=row.get("skipped_calls") if row.get("schema") == 3 else None)


def check_memory(row):
    # observe.py measures PSS once per process. Four DSP threads in a
    # single process do not imply four copies of that process's PSS.
    total = row.get("pss_kib")
    if total is None:
        return
    if type(total) is not int or total < 0:
        raise ValueError("invalid PSS total")
    if "pss_by_pid" in row:
        values = row["pss_by_pid"]
        if (not isinstance(values, dict) or set(values) != {str(t["pid"]) for t in row["active_dsp"]}
                or any(type(v) is not int or v < 0 for v in values.values()) or sum(values.values()) != total):
            raise ValueError("PSS total disagrees with observed processes")


def summarize(rows):
    pss = [r.get("pss_kib") for r in rows]
    def total(key):
        if any(r["schema"] != 3 or r.get(key) is None for r in rows):
            return None
        return sum(r[key] for r in rows)
    return dict(pairs=len(rows), seconds=sum(r["seconds"] for r in rows),
                late_replies=total("late_replies"), skipped_calls=total("skipped_calls"),
                rejected_arms=sum(not r.get("valid", True) for r in rows),
                mismatched_blocks=sum(r.get("mismatches", 0)-r.get("warmup_mismatches", 0) for r in rows),
                blocks=sum(r["cycles"] for r in rows), xruns=sum(r["xruns"] for r in rows),
                deadline_misses=sum(r["deadline_misses"] for r in rows),
                median_pss_kib=median(pss) if None not in pss else None,
                median_processing_ns={k: median(r["processing_ns"][k] for r in rows)
                                      for k in ("p50", "p99", "p999")},
                worst_p999_ns=max(r["processing_ns"]["p999"] for r in rows),
                max_ns=max(r["processing_ns"]["max"] for r in rows),
                policies=observed(w for r in rows for w in r["active_dsp"]),
                caller=observed(r["scheduler_before"] for r in rows),
                latency_samples=sorted({r["latency_samples"] for r in rows}),
                shm_channel_copies=sum(r["shm_channel_copies"] for r in rows))


def distribution(values):
    return dict(median=median(values), lower=sum(x < 0 for x in values),
                equal=values.count(0), higher=sum(x > 0 for x in values))


def difference(pair):
    """The sign is always grouped minus isolated, even in a BA pair."""
    a, b = (pair[mode] for mode in MODES)
    result = {k: b[k] - a[k] if a.get(k) is not None and b.get(k) is not None else None
              for k in ("pss_kib", *COUNTERS)}
    for field in ("processing_ns", "finish_ns"):
        result[field] = {k: b[field][k] - a[field][k] for k in TIMES}
    return result


def paired_changes(pairs):
    """Take differences first. Subtracting separate medians can reverse the sign."""
    deltas = [difference(p) for p in pairs]
    result = {}
    for key in ("pss_kib", *COUNTERS):
        values = [d[key] for d in deltas]
        result[key] = None if None in values else distribution(values)
    for field in ("processing_ns", "finish_ns"):
        result[field] = {k: distribution([d[field][k] for d in deltas]) for k in TIMES}
    return dict(pairs=len(pairs), **result)


def conditions(pair, reasons):
    """Return a stratum only if both sets of observations are comparable."""
    profiles = []
    for mode in MODES:
        arm = pair[mode]
        caller = scheduling_key(arm["caller"])
        workers = [scheduling_key(w) for w in arm["active_dsp"]]
        tids = [w["tid"] for w in arm["active_dsp"] if w["tid"] is not None]
        if len(set(tids)) != len(tids):
            raise ValueError(f"{mode}: duplicate DSP thread")
        if caller is None or None in workers:
            reasons.append(f"{mode}_unknown_scheduler")
        elif len(set(workers)) != 1:
            # Even identical multisets cannot prove that the *same* insert
            # received the higher priority. observe.py does not record slots.
            reasons.append(f"{mode}_mixed_dsp")
        profiles.append((caller, workers))
    a, b = (pair[mode] for mode in MODES)
    if a["schema"] != b["schema"]:
        reasons.append("different_schema")
    if a["transport"] != b["transport"]:
        reasons.append("different_transport")
    if "unknown" in (a["transport"], b["transport"]):
        reasons.append("unknown_transport")
    (ca, wa), (cb, wb) = profiles
    for i, label in enumerate(("policy", "priority")):
        if ca and cb and ca[i] != cb[i]:
            reasons.append("caller_" + label)
        if None not in wa + wb and sorted(w[i] for w in wa) != sorted(w[i] for w in wb):
            reasons.append("dsp_" + label)
    if not reasons:
        return a["schema"], a["transport"], ca, wa[0]


def policy_costs(key, pairs):
    """Both medians and their paired delta always use the same pair numbers."""
    schema, transport, caller, dsp = key

    def cost(rows, get):
        if not rows:
            return None
        a, b = ([get(p[mode]) for p in rows] for mode in MODES)
        return dict(isolated_median=median(a), grouped_median=median(b),
                    grouped_minus_isolated=distribution([y-x for x, y in zip(a, b)]))

    def describe(profile):
        return scheduler(dict(zip(("policy", "priority"), profile)))

    memory = [p for p in pairs if all(p[m]["pss_kib"] is not None for m in MODES)]
    return dict(schema=schema, transport=transport, caller=describe(caller), dsp=describe(dsp),
                pairs=len(pairs), pair_numbers=[p["pair"] for p in pairs],
                pss_pair_numbers=[p["pair"] for p in memory], pss_kib=cost(memory, lambda r: r["pss_kib"]),
                processing_ns={k: cost(pairs, lambda r: r["processing_ns"][k]) for k in TIMES},
                finish_ns={k: cost(pairs, lambda r: r["finish_ns"][k]) for k in TIMES},
                **{k: cost(pairs, lambda r: r[k]) for k in COUNTERS})


def rejection_log(directory):
    # Old timestamped failures may have no observation or even no control.
    # Retain them, but never substitute them for a verified checkpoint.
    result = []
    for path in sorted(directory.glob("rejected-*.json")):
        row = json.loads(path.read_bytes())
        result.append(dict(file=path.name, reason=row["reason"], pair=row["pair"],
                           backend=row["backend"], gui=row["gui"], block_size=row.get("block_size"),
                           evidence=evidence(row)))
    return result


def pair_detail(number, order, files, native, rejected_files):
    entry = dict(pair=number, order=order, rejected_files=rejected_files)
    reasons = []
    if not native:
        reasons.append("missing_control")
    for mode in MODES:
        row = files.get(mode)
        if row is None:
            reasons.append("missing_" + mode)
            entry[mode] = None
        else:
            valid = row.get("valid", True)
            if not valid:
                reasons.append("rejected_" + mode)
            entry[mode] = dict(valid=valid if native else None, reason=row.get("reason"),
                               **evidence(row))
    if rejected_files and not any(r.startswith("rejected_") for r in reasons):
        reasons.append("rejected_attempt")
    profile = conditions(entry, reasons) if native and len(files) == 2 else None
    entry.update(comparable=profile is not None, excluded=reasons,
                 grouped_minus_isolated=difference(entry) if profile is not None else None)
    return entry, profile


def read_pairs(directory, key, orders, opt, identity, native, pending):
    """Preserve the order of checkpoints even across incomplete AB/BA pairs."""
    previous_end = 0
    for number, order in orders.items():
        files = {}
        for mode in order:
            path = directory/f"{key}-{number:02d}-{mode}.json"
            negative = path.with_name("rejected-"+path.name)
            present, failed = path.exists(), negative.exists()
            if not present and not failed:
                pending.append(path.name)
                continue
            if present and failed:
                raise ValueError(f"{path}: conflicting evidence")
            row = json.loads((negative if failed else path).read_bytes())
            if native is not None:
                verify(row, mode, opt, identity, native, rejected=failed)
                check_memory(row)
                if row["pair"] != number or row["started_unix_ns"] < previous_end:
                    raise ValueError(f"{path}: wrong pair or run order")
                previous_end = row["ended_unix_ns"]
            files[mode] = row
        yield number, order, files


def report(directory, seconds=300, pairs=5, blocks=(128, 64)):
    identity = None
    results, deltas, attempts = {}, {}, {}
    details, costs, controls = {}, {}, {}
    pending = []
    rejected = rejection_log(directory)
    by_pair = {}
    for item in rejected:
        key = (item["block_size"], item["gui"], item["pair"])
        by_pair.setdefault(key, []).append(item["file"])
    orders = {}
    for number, mode in schedule(pairs):
        orders.setdefault(number, []).append(mode)

    for block in blocks:
        control = directory/f"{block}-control-00-native.json"
        native = None
        if control.exists():
            native = json.loads(control.read_bytes())
            if not isinstance(native, dict):
                raise ValueError(f"{control}: invalid native checkpoint")
        opt = SimpleNamespace(block=block, cycles=(48000*seconds+block-1)//block, gui=False,
                              record_flag=native.get("record_flag", False) if native else False)
        if native is None:
            pending.append(control.name)
        else:
            if identity is None:
                identity = native["identity"]
            if (native["pair"] != 0 or type(opt.record_flag) is not bool
                    or isinstance(identity, dict) and identity.get("record_flag", opt.record_flag) is not opt.record_flag):
                raise ValueError(f"{control}: invalid native checkpoint or record_flag")
            verify(native, "native", opt, identity, None)
            controls[str(block)] = evidence(native)
        for view in ("closed", "open"):
            opt.gui = view == "open"
            key = f"{block}-{view}"
            details[key] = []
            strata = {}
            complete, valid, comparable = [], [], []
            for number, order, files in read_pairs(directory, key, orders, opt, identity, native, pending):
                item, profile = pair_detail(number, order, files, native,
                                            by_pair.get((block, opt.gui, number), []))
                details[key].append(item)
                if native is None or len(files) < 2:
                    continue
                complete.append(files)
                if all(r.get("valid", True) for r in files.values()):
                    valid.append(files)
                if profile is not None:
                    comparable.append(files)
                    strata.setdefault(profile, []).append(item)
            for bucket, rows in ((attempts, complete), (results, valid)):
                if rows:
                    bucket[key] = {m: summarize([p[m] for p in rows]) for m in MODES}
            if comparable:
                deltas[key] = paired_changes(comparable)
                costs[key] = [policy_costs(k, v) for k, v in strata.items()]
    clean = not pending and not rejected
    requested = {k: identity.get(k) for k in ("normal", "rtkit")} if isinstance(identity, dict) else None
    return dict(coverage_complete=not pending, complete=clean, clean=clean, attempts=attempts,
                rejected=rejected, pending=pending, paired=results, grouped_minus_isolated=deltas,
                requested=requested, controls=controls, pair_details=details, by_policy=costs,
                comparable_complete=clean and all(p["comparable"] for runs in details.values() for p in runs))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--blocks", type=int, nargs="+", choices=(64, 128, 256, 512, 1024), default=[128, 64])
    parser.add_argument("--seconds", type=int, default=300)
    parser.add_argument("--pairs", type=int, default=5)
    opt = parser.parse_args()
    if not 1 <= opt.pairs <= 100 or opt.seconds < 1:
        parser.error("choose 1..100 pairs and a positive duration")
    print(json.dumps(report(opt.directory, opt.seconds, opt.pairs, opt.blocks), indent=2))
