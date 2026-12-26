#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Парное сравнение A/B для Linux-аудиохоста. Читает один JSON или stdin."""
import argparse
import json
import re
import sys
from statistics import median

GUI = ("open", "paint", "edit", "close", "reopen")
CONDITIONS = ("manifest_sha256", "sample_rate", "block_size", "instances", "gui")
COUNTERS = ("cycles", "dropped", "xruns", "pss_peak_kib", "processes_peak", "resource_samples")
DIGESTS = ("pcm_sha256", "state_sha256", "restored_sha256")
METRICS = ("p50_ns", "p95_ns", "p999_ns", "max_ns", "outliers", "deadline_misses",
           "xruns", "pss_peak_kib", "processes_peak")
MIN_PAIRS = 5
MIN_CYCLES = 10000
MIN_SECONDS = 300


def require(ok, message):
    if not ok:
        raise ValueError(message)


def fields(obj, keys, label):
    require(type(obj) is dict and obj.keys() == set(keys), f"Неверные поля {label}")


def number(n, minimum=1):
    return type(n) is int and minimum <= n <= 2**63 - 1


def digest(s):
    return isinstance(s, str) and re.fullmatch("[0-9a-f]{64}", s)


def load_object(items):
    result = dict(items)
    require(len(items) == len(result), "Повтор ключа JSON")
    return result


def validate_run(run):
    fields(run, ("pair", "side", "order", "conditions", "gui_checks", "finish_ns",
                 *COUNTERS, *DIGESTS), "прогона")
    require(number(run["pair"]) and run["side"] in ("A", "B") and
            number(run["order"]) and run["order"] <= 2, "Неверная пара или порядок")
    cond = run["conditions"]
    fields(cond, CONDITIONS, "условий")
    require(digest(cond["manifest_sha256"]) and cond["gui"] in ("open", "closed") and
            all(number(cond[k]) for k in ("sample_rate", "block_size", "instances")),
            "Неверные условия")
    fields(run["gui_checks"], GUI, "проверки GUI")
    require(all(type(v) is bool for v in run["gui_checks"].values()), "Нужны результаты GUI")
    require(all(digest(run[k]) for k in DIGESTS), "Ожидается SHA-256 в нижнем регистре")
    require(all(number(run[k], 0 if k in ("xruns", "dropped") else 1) for k in COUNTERS),
            "Неверный счётчик")
    hist = run["finish_ns"]
    require(type(hist) is list and hist, "Нет измерений")
    previous = total = 0
    for row in hist:
        require(type(row) is list and len(row) == 2 and number(row[0]) and number(row[1])
                and row[0] > previous, "Нужны возрастающие пары [наносекунды, количество]")
        previous = row[0]
        total += row[1]
    require(total + run["dropped"] == run["cycles"], "Число циклов не сходится")


def pair_runs(data):
    fields(data, ("schema_version", "source", "profiles", "runs"), "документа")
    require(number(data["schema_version"]) and data["schema_version"] == 1, "Неизвестная версия")
    require(data["source"] in ("synthetic", "measured"), "Нужен источник измерений")
    profiles = data["profiles"]
    fields(profiles, ("A", "B"), "профилей")
    for profile in profiles.values():
        fields(profile, ("runtime", "host_mode"), "профиля")
        name = profile["runtime"]
        require(isinstance(name, str) and re.fullmatch(r"[a-zA-Z0-9_.+-]{1,96}", name)
                and profile["host_mode"] in ("shared", "isolated"), "Неверный профиль")
    changed = [key for key, value in profiles["A"].items() if profiles["B"][key] != value]
    require(len(changed) == 1, "Менять только runtime или только host_mode")
    runs = data["runs"]
    require(type(runs) is list and runs, "Пустая серия")
    pairs = {}
    for i, run in enumerate(runs, 1):
        try:
            validate_run(run)
        except ValueError as exc:
            raise ValueError(f"Прогон {i}. {exc}") from exc
        pair = pairs.setdefault(run["pair"], {})
        require(run["side"] not in pair, "Повтор стороны пары")
        pair[run["side"]] = run
    groups = {}
    for key, pair in sorted(pairs.items()):
        require(len(pair) == 2, f"Неполная пара {key}")
        a, b = pair["A"], pair["B"]
        require(a["conditions"] == b["conditions"] and a["order"] != b["order"]
                and a["cycles"] == b["cycles"] and a["resource_samples"] == b["resource_samples"],
                f"Разные условия, порядок или объём в паре {key}")
        cond = tuple(a["conditions"][k] for k in CONDITIONS)
        groups.setdefault(cond, []).append((a, b))
    return changed[0], groups


def quantile(run, permille):
    # Nearest rank on the exact histogram. Never trim late observations.
    target = (run["cycles"] - run["dropped"]) * permille
    cumulative = 0
    for ns, count in run["finish_ns"]:
        cumulative += count
        if cumulative * 1000 >= target:
            return ns


def statistics(run, fence):
    hist = run["finish_ns"]
    cond = run["conditions"]
    budget = cond["block_size"] * 10**9
    misses = sum(n for t, n in hist if t * cond["sample_rate"] > budget)
    return {
        "cycles": run["cycles"], "dropped": run["dropped"], "resource_samples": run["resource_samples"],
        "p50_ns": quantile(run, 500), "p95_ns": quantile(run, 950),
        "p999_ns": quantile(run, 999), "max_ns": hist[-1][0],
        "outliers": sum(n for t, n in hist if t > fence), "deadline_misses": misses,
        "xruns": run["xruns"], "pss_peak_kib": run["pss_peak_kib"],
        "processes_peak": run["processes_peak"],
    }


def compare_pair(a, b):
    q3 = quantile(a, 750)
    rate = a["conditions"]["sample_rate"]
    block = a["conditions"]["block_size"]
    # A shared baseline fence, with a 1% cycle floor for nearly flat histograms.
    fence = q3 + max(3 * (q3 - quantile(a, 250)), block * 10**7 // rate)
    left, right = statistics(a, fence), statistics(b, fence)
    delta = {k: right[k] - left[k] for k in METRICS}
    issues = []
    frames = a["cycles"] * block
    if a["cycles"] < MIN_CYCLES or frames < MIN_SECONDS * rate:
        issues.append("short_run")
    if a["resource_samples"] * 10 * rate < frames:
        issues.append("sparse_resources")
    if right["p999_ns"] * 10 * rate > 9 * block * 10**9:
        issues.append("low_headroom")
    if a["pcm_sha256"] != b["pcm_sha256"]:
        issues.append("pcm_mismatch")
    if a["state_sha256"] != b["state_sha256"]:
        issues.append("state_mismatch")
    for run, stats in ((a, left), (b, right)):
        side = run["side"]
        if run["state_sha256"] != run["restored_sha256"]:
            issues.append(side + "_restore_failed")
        issues.extend(side + "_gui_" + key for key in GUI if not run["gui_checks"][key])
        for key in ("dropped", "deadline_misses", "xruns"):
            if stats[key]:
                issues.append(side + "_" + key)
    issues.extend("worse_" + k for k in METRICS if delta[k] > 0)
    return {"pair": a["pair"], "first": "A" if a["order"] == 1 else "B",
            "seconds_per_side": frames / rate, "outlier_fence_ns": fence,
            "pcm_identical": "pcm_mismatch" not in issues,
            "state_identical": not any(s in issues for s in ("state_mismatch", "A_restore_failed",
                                                            "B_restore_failed")),
            "gui_passed": all(all(r["gui_checks"].values()) for r in (a, b)),
            "A": left, "B": right, "delta": delta, "issues": issues}


def summarize(pairs):
    rows = [compare_pair(a, b) for a, b in pairs]
    issues = {issue for row in rows for issue in row["issues"]}
    if len(rows) < MIN_PAIRS:
        issues.add("few_pairs")
    if abs(sum(1 if r["first"] == "A" else -1 for r in rows)) > 1:
        issues.add("order_imbalance")
    if len({a["cycles"] for a, _ in pairs}) != 1:
        issues.add("unequal_exposure")
    if len({(a["pcm_sha256"], a["state_sha256"]) for a, _ in pairs}) != 1:
        issues.add("unstable_reference")
    totals = {}
    for side in ("A", "B"):
        totals[side] = {k: sum(row[side][k] for row in rows)
                        for k in ("cycles", "dropped", "resource_samples", "outliers",
                                  "deadline_misses", "xruns")}
    worst = {side: {key: max(row[side][key] for row in rows)
                    for key in ("p999_ns", "max_ns", "pss_peak_kib", "processes_peak")}
             for side in ("A", "B")}
    return {
        "conditions": pairs[0][0]["conditions"], "pairs": len(rows), "worst": worst,
        "seconds_per_side": sum(row["seconds_per_side"] for row in rows), "totals": totals,
        "median_paired_delta": {k: median(r["delta"][k] for r in rows) for k in METRICS},
        "issues": sorted(issues), "results": rows,
    }


def compare(data):
    factor, groups = pair_runs(data)
    summaries = [summarize(pairs) for pairs in groups.values()]
    issues = {issue for group in summaries for issue in group["issues"]}
    # Both GUI loads must be covered for every manifest/rate/block/instance count.
    if any((*key[:-1], mode) not in groups for key in groups for mode in ("open", "closed")):
        issues.add("missing_gui_condition")
    rows = [r for group in summaries for r in group["results"]]
    latency = all(100 * r["B"]["p999_ns"] <= 95 * r["A"]["p999_ns"] for r in rows)
    savings = factor == "host_mode" and all(
        100 * r["B"]["pss_peak_kib"] <= 90 * r["A"]["pss_peak_kib"]
        and r["delta"]["processes_peak"] < 0 for r in rows)
    if not latency and not savings:
        issues.add("no_consistent_gain")
    if data["source"] == "synthetic":
        decision = "simulation_only"
    elif issues:
        decision = "do_not_promote_B"
    else:
        decision = "consider_B_for_validation"
    return {"schema_version": 1, "source": data["source"], "profiles": data["profiles"],
            "factor": factor, "pairs": len(rows), "groups": summaries,
            "consistent_tail_gain": latency, "consistent_resource_gain": savings,
            "issues": sorted(issues), "recommendation": decision}


def example():
    runs = []
    for pair in range(1, 11):
        for side in ("A", "B"):
            base = 400000 if side == "A" else 350000
            runs.append({
                "pair": pair, "side": side, "order": 1 if (side == "A") == (pair % 2 == 1) else 2,
                "conditions": {"manifest_sha256": "a" * 64, "sample_rate": 48000,
                               "block_size": 128, "instances": 4,
                               "gui": "open" if pair <= 5 else "closed"},
                "cycles": 112500, "dropped": 0, "xruns": 0,
                "finish_ns": [[base - 20000, 40000], [base, 30000], [base + 20000, 42200],
                              [base + 100000, 297], [base + 200000, 3]],
                "resource_samples": 300, "pss_peak_kib": 400000 if side == "A" else 300000,
                "processes_peak": 6 if side == "A" else 3,
                "gui_checks": dict.fromkeys(GUI, True), "pcm_sha256": "b" * 64,
                "state_sha256": "c" * 64, "restored_sha256": "c" * 64,
            })
    return {"schema_version": 1, "source": "synthetic", "runs": runs,
            "profiles": {"A": {"runtime": "wine-demo", "host_mode": "isolated"},
                         "B": {"runtime": "wine-demo", "host_mode": "shared"}}}


def human(report):
    print("A → B", report["profiles"]["A"][report["factor"]], "→",
          report["profiles"]["B"][report["factor"]], "· изменения B минус A")
    for group in report["groups"]:
        c = group["conditions"]
        print(f"{c['manifest_sha256'][:12]} · {c['sample_rate']} Гц / {c['block_size']} кадров · "
              f"{c['instances']} экз. · GUI {c['gui']} · пар {group['pairs']} · "
              f"{group['seconds_per_side']:.1f} с на вариант")
        for side, totals in group["totals"].items():
            print(f"  {side} циклов {totals['cycles']}, потеряно {totals['dropped']}, "
                  f"выбросов {totals['outliers']}, пропусков срока {totals['deadline_misses']}, "
                  f"xruns {totals['xruns']}")
            w = group["worst"][side]
            print(f"    Худшие p99.9 {w['p999_ns'] / 1000:.3f} мкс, максимум {w['max_ns'] / 1000:.3f} мкс, "
                  f"PSS {w['pss_peak_kib']} КиБ, процессов {w['processes_peak']}")
        d = group["median_paired_delta"]
        print(f"  Медиана разниц p99.9 {d['p999_ns'] / 1000:+.3f} мкс, "
              f"максимума {d['max_ns'] / 1000:+.3f} мкс, пика PSS {d['pss_peak_kib']:+g} КиБ, "
              f"пика числа процессов {d['processes_peak']:+g}")
        if group["issues"]:
            print("  " + ", ".join(group["issues"]))
    print("Общие замечания —", ", ".join(report["issues"]) or "нет")
    print({"simulation_only": "Синтетика. Рекомендации по хосту нет.",
           "do_not_promote_B": "Нет оснований переходить на B.",
           "consider_B_for_validation": "B можно передать на длительную проверку."}
          [report["recommendation"]])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("input", nargs="?", help="файл результатов или - для stdin")
    parser.add_argument("--json", action="store_true", help="полный отчёт с каждой парой")
    parser.add_argument("--example", action="store_true", help="вывести синтетические данные")
    args = parser.parse_args()
    if args.example:
        if args.input or args.json:
            parser.error("--example используется отдельно")
        print(json.dumps(example(), indent=2))
        return
    if not args.input:
        parser.error("укажите файл, - или --example")
    try:
        if args.input == "-":
            data = json.load(sys.stdin, object_pairs_hook=load_object)
        else:
            with open(args.input, encoding="utf-8") as stream:
                data = json.load(stream, object_pairs_hook=load_object)
        report = compare(data)
    except (OSError, ValueError, RecursionError) as exc:
        parser.error(str(exc))
    if args.json:
        print(json.dumps(report, ensure_ascii=False, indent=2))
    else:
        human(report)


if __name__ == "__main__":
    main()
