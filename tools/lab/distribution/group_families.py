#!/usr/bin/python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Сверить серии Lab Gain и показать причины запрета группировки. Только чтение."""
import argparse
from collections import defaultdict
import hashlib
import json
from pathlib import Path
import sys

if __package__:
    from . import group_readiness as ready
else:
    sys.dont_write_bytecode = True
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    import group_readiness as ready


def canonical(obj):
    return json.dumps(obj, sort_keys=True, allow_nan=False, separators=(",", ":"))


def verify_archive(sched, kind, path, by_digest):
    """Select only caller-supplied folders, in the archive's original order."""
    series = sched.series
    blob = series.read(path)
    saved = json.loads(blob, object_pairs_hook=series.unique)
    ids = [row["report_sha256"] for row in saved["inputs"]] if kind == "series" else saved["reports"]
    series.check(type(ids) is list and ids and len(set(ids)) == len(ids) and
                 all(key in by_digest for key in ids), "Сводка ссылается на чужие или повторные измерения")
    folders = [by_digest[key] for key in ids]
    if kind == "series":
        actual = series.analyze(folders)
        if "pss_controls" not in saved:
            series.check(len(ids) == 1, "Неизвестная версия сводки")
            receipt = ready.check_archive(series, actual, path)
            series.check(receipt["sha256"] == hashlib.sha256(blob).hexdigest(), "Сводка изменилась")
        else:
            series.check(canonical(saved) == canonical(actual), "Расхождение с series.json")
    else:
        series.check(canonical(saved) == canonical(sched.analyze(folders)), "Расхождение с sched-report.json")
    return dict(kind=kind, reports=ids, sha256=hashlib.sha256(blob).hexdigest())


def role_summary(role):
    if role is None:
        return None
    return {k: role[k] for k in ("processes", "threads", "rt_threads", "unknown_threads",
                                  "rt_process_range", "limitations")}


def condition(sched, rt, group, paths):
    series = sched.series
    count, block = group["cycles"], group["block_size"]
    minimum = max(rt.MIN_CYCLES, (rt.MIN_SECONDS * series.RATE + block - 1) // block)
    issues = dict(group["limitations"])
    if count < minimum:
        issues["duration"] = f"После прогрева требуется минимум {minimum} циклов на прогон."
    if group["pairs"] < rt.MIN_PAIRS or abs(group["AB"] - group["BA"]) > 1:
        issues["pairs"] = f"Для каждого режима GUI нужны от {rt.MIN_PAIRS} пар с разницей AB и BA не более одной."
    if len({r["pss_samples"] for r in group["runs"]}) > 1:
        issues["unequal_samples"] = "Число срезов PSS неодинаково. Нужен единый график без обрезки."
    pairs, observed = [], []
    profiles = defaultdict(set)
    for i in range(0, len(group["runs"]), 2):
        rows = group["runs"][i:i+2]
        index = rows[0]["report"]
        series.check(index == rows[1]["report"], "Пара разорвана между отчётами")
        path = paths[index - 1]
        gaps = {}

        def gap(gate, code, field, value, action, pair=None):
            gaps[code] = action

        pair = ready.compare_pair(series, rt, path, rows, gap)
        pair["input"] = index
        pair["scheduler"] = {}
        for row in rows:
            mode = row["confirmed_mode"]
            side = sched.MODES[mode]
            run = sched.analyze_run(row, path, group["budget_floor_ns"])
            observed.append(run)
            profiles[mode].add(canonical([run[k] for k in
                                         ("caller_before", "caller_after", "roles", "realtime_log")]))
            roles = run["roles"]
            pair["scheduler"][side] = dict(
                caller=run["caller_before"], after=run["caller_after"],
                caller_rt=run["caller_rt_at_both_boundaries"], bridge=run["realtime_log"],
                loader=role_summary(roles["loader"]), hosts=role_summary(roles["hosts"]),
                limitations=run["limitations"])
            if run["limitations"]:
                gaps[f"observation_{side}"] = ". ".join(run["limitations"])
            hosts = roles["hosts"]
            if hosts is None or hosts["rt_process_range"] is None:
                gaps[f"host_rt_{side}"] = "Полнота наблюдения RT-потоков хостов не подтверждена."
            elif hosts["rt_process_range"][0] < hosts["processes"]:
                gaps[f"host_rt_{side}"] = "Не подтверждено наличие RT-потока в каждом хосте."
            timing = run["timing_ns"]
            pair[side]["processing_max_ns"] = timing["processing"]["max"] if timing["processing"] else None
            if timing["processing"] and timing["processing"]["max"] * series.RATE > block * 10**9:
                gaps[f"processing_overrun_{side}"] = "Максимум обработки превысил период целого блока."
        for phase in ("processing", "wake"):
            metric = phase + "_p999_ns"
            if metric not in pair["delta"]:
                gaps["missing_" + metric] = "Нет данных для сравнения p99,9 этого этапа."
            elif pair["delta"][metric] > 0:
                gaps["worse_" + metric] = "У B вырос p99,9 " + (
                    "обработки." if phase == "processing" else "опоздания пробуждения.")
        pair["issues"] = gaps
        pairs.append(pair)

    if any(len(values) > 1 for values in profiles.values()):
        issues["policy_drift"] = "Для одного размещения различаются снимки потоков или параметры планирования."
    misses = {side: sum(pair[side]["deadline_misses"] for pair in pairs) for side in "AB"}
    failed = sorted(set(issues).union(*(p["issues"] for p in pairs)))

    # A recorded failure wins over missing observations. Unknown is never a pass.
    def verdict(bad, missing):
        return False if bad else None if missing else True

    hosts = [r["roles"]["hosts"] for r in observed]
    checks = dict(
        deadlines=not any(misses.values()),
        processing_within_period=verdict(any(k.startswith("processing_overrun_") for k in failed),
                                         "processing" in issues),
        finish_tail=not any(k in failed for k in ("worse_p95_ns", "worse_p999_ns", "worse_p99_ns",
                                                  "worse_max_ns", "worse_outliers", "low_headroom")),
        processing_tail=verdict("worse_processing_p999_ns" in failed, "missing_processing_p999_ns" in failed),
        wake_tail=verdict("worse_wake_p999_ns" in failed, "missing_wake_p999_ns" in failed),
        duration=count >= minimum, balanced_pairs="pairs" not in issues, gui_complete=False,
        pss_coverage=(all(series.complete_pss(row) for row in group["runs"]) and "sparse_pss" not in issues)
        if group["observation"]["pss"] else None,
        caller_rt=all(r["caller_rt_at_both_boundaries"] for r in observed),
        snapshot_complete=(all(series.snapshot_complete(r) for r in group["runs"])
                           if group["observation"]["thread_snapshot"] else None),
        all_hosts_rt=verdict(
            any(h and h["rt_process_range"] and h["rt_process_range"][1] < h["processes"] for h in hosts),
            any(not h or not h["rt_process_range"] or h["rt_process_range"][0] < h["processes"] for h in hosts)),
        dsp_rt=None)
    result = dict(decision="blocked", checks=checks, observation=group["observation"],
                  seconds_per_run=group["seconds_per_run"],
                  minimum_cycles=minimum, headless_pairs=group["pairs"], AB=group["AB"], BA=group["BA"],
                  misses=misses, issues=issues, failures=failed, pairs=pairs)
    # Pass verified per-run policies to the strict scheduler matcher. Its
    # position-aware control excludes changes hidden by aggregate medians.
    control = dict(build_sha256=group["build_sha256"], block_size=block, cycles=count,
                   **group["observation"], scheduler_constant=group["scheduler_constant"],
                   limitations=group["limitations"], runs=observed,
                   drift={mode for mode, values in profiles.items() if len(values) > 1})
    return result, control


def controls_for(sched, controls, loose):
    """Require both series.py and sched_report.py to accept an observation contrast."""
    matched = []
    for row in sched.controls(controls):
        key = row["thread_snapshot"], row["mode"]
        base = loose.get(key)
        reasons = list(row["excluded"])
        if base is None and not reasons:
            reasons.append("Нет парного контроля PSS для этой настройки снимка.")
        elif base and base["excluded"]:
            reasons.append(base["excluded"])
        elif base and base["processing_p999_on_minus_off_ns"] is None:
            reasons.append("В сводке отсутствует полный контроль p99,9 обработки.")
        if any(c["thread_snapshot"] == key[0] and key[1] in c["drift"] for c in controls):
            reasons.append("Профиль потоков внутри одного размещения менялся.")
        if not reasons:
            for stage in ("finish", "processing"):
                sched.series.check(row["on_minus_off"][stage + "_p999_ns"] ==
                                   base[stage + "_p999_on_minus_off_ns"], "Оценки влияния PSS расходятся")
        matched.append(dict(thread_snapshot=key[0], mode=key[1], excluded=reasons,
                            on_minus_off=None if reasons else row["on_minus_off"]))
    return matched


def family(sched, rt, data, groups, paths, common):
    first = groups[0]
    conditions, controls = [], []
    for group in groups:
        item, control = condition(sched, rt, group, paths)
        conditions.append(item)
        controls.append(control)
    loose = {(r["thread_snapshot"], r["mode"]): r for r in data["pss_controls"]
             if all(r[k] == first[k] for k in ("build_sha256", "block_size", "cycles"))}
    matched = controls_for(sched, controls, loose)
    failures = {item["code"] for item in common}
    for item in conditions:
        failures.update(item["failures"])
    if any(row["excluded"] for row in matched):
        failures.add("unmatched_pss_control")
    # A bad control run is still a failure. Never pool counts or import a
    # positive check from another observation variant.
    checks = {}
    for key in conditions[0]["checks"]:
        values = [condition["checks"][key] for condition in conditions]
        checks[key] = False if False in values else None if None in values else True
    checks["pss_controls_matched"] = not any(row["excluded"] for row in matched)
    return dict(build_sha256=first["build_sha256"], block_size=first["block_size"], cycles=first["cycles"],
                checks=checks,
                decision="blocked", failures=sorted(failures), eligible_pairs={"open": 0, "closed": 0},
                conditions=conditions, controls=matched)


def assess(folders, series_files=(), scheduler_files=()):
    sched = ready.sibling("../wine_probe/sched_report.py")
    series = sched.series
    rt = ready.sibling("rt_compare.py")
    paths = [Path(p) for p in folders]
    series.check(1 <= len(paths) <= 64 and all(p.is_dir() and p.absolute() == p.resolve() for p in paths),
                 "Нужны от 1 до 64 каталогов runner без ссылок")
    data = series.analyze(paths)  # rejects duplicate measurements even across builds
    series.check(data["auto_grouping_allowed"] is False, "Неожиданная политика исходной серии")
    by_digest = {item["report_sha256"]: path for item, path in zip(data["inputs"], paths, strict=True)}
    series.check(len(by_digest) == len(paths), "Повтор отчёта")
    archives = [verify_archive(sched, kind, path, by_digest)
                for kind, files in (("series", series_files), ("scheduler", scheduler_files)) for path in files]
    # The runner has a pinned sample rate, runtime, Gain binary and instance count.
    # Within each family, snapshot and PSS variants stay separate for admission.
    buckets = defaultdict(list)
    for group in data["groups"]:
        buckets[group["build_sha256"], group["block_size"], group["cycles"]].append(group)
    common = []

    def gap(gate, code, field, observed, action):
        common.append(dict(gate=gate, code=code, field=field, observed=observed, action=action))

    ready.missing_contracts(gap, rt)
    gap("scheduler", "dsp_role_unknown", "DSP", None,
        "Связать поток с вызовом DSP. Снимок после прогрева не доказывает его роль или режим во время обработки.")
    families = [family(sched, rt, data, groups, paths, common) for groups in buckets.values()]
    return dict(schema_version=1, decision="blocked", auto_grouping_allowed=False, reports=list(by_digest),
                sample_rate=data["sample_rate"], instances=data["instances"], gain_sha256=data["gain_sha256"],
                runtime_sha256=data["runtime_sha256"], archives=archives, families=families, common_gaps=common)


def human(report):
    print("ОБЪЕДИНЕНИЕ ЗАПРЕЩЕНО. A — отдельные хосты, B — общий. Пары разных условий не суммируются.")
    for family_result in report["families"]:
        print(f'\nСборка {family_result["build_sha256"][:12]}, {report["sample_rate"]} Гц, '
              f'блок {family_result["block_size"]}, {family_result["cycles"]} циклов. '
              'Допуск запрещён. Пригодных пар open/closed нет.')
        if not family_result["checks"]["deadlines"]:
            print("  Пропущен срок хотя бы одного блока. Отказ распространяется на всё семейство.")
        if not family_result["checks"]["finish_tail"]:
            print("  Не пройдена проверка хвостовых задержек полного цикла.")
        for item in family_result["conditions"]:
            obs = item["observation"]
            print(f'  PSS {"вкл" if obs["pss"] else "выкл"}, снимок {"есть" if obs["thread_snapshot"] else "нет"}, '
                  f'{item["seconds_per_run"]:.3f} с, AB/BA {item["AB"]}/{item["BA"]}. '
                  f'Пропуски срока A/B {item["misses"]["A"]}/{item["misses"]["B"]}.')
            notes = {}
            for pair in item["pairs"]:
                print(f'    Вход №{pair["input"]}, пара {pair["pair"]} {pair["order"]}. '
                      f'p99,9 полного цикла B − A {pair["delta"]["p999_ns"]/1000:+.3f} мкс. '
                      f'Пропуски A/B {pair["A"]["deadline_misses"]}/{pair["B"]["deadline_misses"]}.')
                labels = {"p50_ns": "p50", "p95_ns": "p95", "p99_ns": "p99", "p999_ns": "p99,9",
                          "max_ns": "максимум", "outliers": "число выбросов",
                          "deadline_misses": "пропуски срока"}
                worse = [label for key, label in labels.items() if pair["delta"][key] > 0]
                if worse:
                    print("      У общего хоста выросли показатели полного цикла — " + ", ".join(worse) + ".")
                for code, reason in pair["issues"].items():
                    if code.startswith("processing_overrun_"):
                        side = code[-1]
                        print(f'      {side}. {reason} Измерено {pair[side]["processing_max_ns"]} нс.')
                    elif code in ("worse_processing_p999_ns", "worse_wake_p999_ns"):
                        print(f'      {reason} Разница {pair["delta"][code[6:]] / 1000:+.3f} мкс.')
                    elif not code.startswith("worse_"):
                        notes[reason] = None
            for text in dict.fromkeys([*item["issues"].values(), *notes]):
                print(f"    {text}")
        for row in family_result["controls"]:
            delta = row["on_minus_off"]
            text = " ".join(row["excluded"]) if delta is None else (
                f'медиана p99,9 полного цикла с опросом минус без него {delta["finish_p999_ns"]/1000:+.3f} мкс. '
                'Только наблюдение, причинность не установлена.')
            label = "отдельные хосты" if row["mode"] == "isolated" else "общий хост"
            print(f"  Контроль PSS ({label}) — {text}")
    print("\nОбщие препятствия для всех семейств")
    for item in report["common_gaps"]:
        print(f'  {item["field"]} — {item["action"]}')


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("runner", nargs="+", type=Path, help="каталоги результатов runner")
    parser.add_argument("--series", action="append", default=[], type=Path, help="сверить series.json")
    parser.add_argument("--scheduler", action="append", default=[], type=Path, help="сверить sched-report.json")
    parser.add_argument("--json", action="store_true")
    args = parser.parse_args(argv)
    try:
        result = assess(args.runner, args.series, args.scheduler)
    except (OSError, ValueError, KeyError, TypeError, IndexError, AttributeError, RuntimeError) as error:
        parser.error(f"ОБЪЕДИНЕНИЕ ЗАПРЕЩЕНО. Не удалось подтвердить исходные данные. {error}")
    if args.json:
        print(json.dumps(result, ensure_ascii=False, sort_keys=True, allow_nan=False))
    else:
        human(result)
    return 1


if __name__ == "__main__":
    sys.exit(main())
