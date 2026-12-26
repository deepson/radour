#!/usr/bin/python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Офлайн-проверка GUI-серии ClickProbe. Только чтение, без выдачи допуска проекту."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import sys

if __name__ == "__main__":
    sys.dont_write_bytecode = True

HERE = Path(__file__).resolve().parent
LONG_1 = "9539d2496f6eb2b05f68bd9791090c5dbafd252ecd84326c20355a6c713cbbc3"
HOST = "c246d49a37807e2830da27db707157143e1bedaf035b4f0bed37ffcf39881a4f"
SOURCE = "eda8d4669e9bada3445983ee9ce42a255ea16cc116627421957e78185183b2c8"
PHASES = ("finish_ns", "processing_ns", "wake_ns")
STATS = ("p50", "p95", "p99", "p999", "max")
GAPS = {
    "single_module": "Четыре копии одной ClickProbe.dll не проверяют разные эффекты.",
    "no_project": "Нет сохранённого графа проекта, привязки слотов и проверки отказов.",
    "unknown_xruns": "Аппаратные срывы звука неизвестны.",
    "partial_gui": "Видимость окон и отклик не подтверждают редактирование и повторное открытие в DAW.",
    "partial_resources": "Измерены память хостов и CPU вызывающего потока. Нет полного учёта CPU проекта.",
    "unknown_dsp": "Снимок потоков не устанавливает режим DSP на протяжении всего прогона.",
    "no_pss_control": "Нет парного контроля влияния опроса памяти.",
}


def check(condition, message):
    if not condition:
        raise ValueError(message)


def readers():
    # Only import the adjacent offline verifiers. No search in the measurement directory.
    wine = HERE.parents[1] / "wine_probe"
    check((wine / "gui_groups.py").is_file() and (HERE.parent / "rt_compare.py").is_file(),
          "Нужны gui_groups.py и rt_compare.py из интегрированной поставки")
    saved = sys.path.copy()
    try:
        sys.path[:0] = [str(wine), str(HERE.parent)]
        import gui_groups
        import rt_compare
        for module, folder in ((gui_groups, wine), (gui_groups.series, wine), (gui_groups.current, wine),
                               (gui_groups.private_click, wine.parent / "ui_win_probe"), (rt_compare, HERE.parent)):
            check(Path(module.__file__).resolve().parent == folder, "Чужой модуль проверки")
        return gui_groups, rt_compare
    finally:
        sys.path[:] = saved


def sha(blob):
    return hashlib.sha256(blob).hexdigest()


def histogram(directory, row, bench):
    """Use only the measured histogram and counters. No inferred GUI checks or hardware xruns."""
    series = bench.series
    stem = directory / row["name"]
    data = series.read(stem.with_suffix(".json"))
    log = series.read(stem.with_suffix(".log"))
    check(sha(data) == row["raw_sha256"] and sha(log) == row["log_sha256"], "Изменились исходные данные")
    raw = series.decode(data)
    for phase in PHASES:
        check(type(row[phase]) is dict and row[phase].keys() == set(STATS), "Неполные квантили")
        series.ordered_stats(row[phase], raw["cycles"])
    series.check_snapshot(row["thread_snapshot"])
    check(series.complete_pss(row) and row["samples"] == row["rss_samples"], "Неполный учёт PSS или RSS")
    for key in ("hosts_pss_peak_kib", "hosts_rss_peak_kib", "hosts_max", "samples"):
        series.number(row[key], 1)
    # Check every sample, not just its maximum. The observer log is embedded JSON.
    lines = log.decode("utf-8", errors="replace").splitlines()
    samples, = [series.decode(line[13:]) for line in lines if line.startswith("LAB_OBSERVER ")]
    check(len(samples) == row["samples"], "Неверное число отсчётов памяти")
    for sample in samples:
        series.number(sample["pss_kib"], 1)
        series.number(sample["rss_kib"], sample["pss_kib"])
        series.match(sample, dict(hosts=row["expected_hosts"], inaccessible=0))
    check(sum(line.startswith("LAB_CLICK_GROUP") for line in lines) == 1, "Повтор маркера GUI")
    return dict(cycles=raw["cycles"], finish_ns=raw["finish_ns"], dropped=raw["dropped"],
                xruns=raw["xruns"], resource_samples=row["samples"], processes_peak=row["hosts_max"],
                pss_peak_kib=row["hosts_pss_peak_kib"],
                conditions=dict(sample_rate=raw["sample_rate"], block_size=raw["block_size"]))


def screen(a, b, rate, block):
    """One same-GUI pair. A always denotes isolated. Keep integer nanoseconds through all gates."""
    issues = []
    differences = {}
    for phase in PHASES:
        differences[phase] = {}
        for metric in STATS:
            x, y = a[phase][metric], b[phase][metric]
            check(type(x) is int and type(y) is int and min(x, y) >= 0, "Нужны целые наносекунды")
            differences[phase][metric] = y - x
            if y > x and (phase != "wake_ns" or metric == "p999"):
                issues.append("worse_" + phase + "_" + metric)
    for side, run in (("A", a), ("B", b)):
        if run["deadline_misses"]:
            issues.append(side + "_deadline")
        if run["processing_ns"]["max"] * rate > block * 10**9:
            issues.append(side + "_processing_overrun")
        if run["finish_ns"]["p999"] * rate * 10 > block * 10**9 * 9:
            issues.append(side + "_low_headroom")
    for metric in ("hosts_pss_peak_kib", "hosts_rss_peak_kib", "hosts_max", "caller_cpu_ns", "outliers"):
        differences[metric] = b[metric] - a[metric]
        if differences[metric] > 0:
            issues.append("worse_" + metric)
    savings = (100 * b["hosts_pss_peak_kib"] <= 90 * a["hosts_pss_peak_kib"]
               and b["hosts_max"] < a["hosts_max"])
    if not savings:
        issues.append("no_consistent_memory_gain")
    return dict(delta=differences, memory_gain=savings,
                p999_regressions=[p for p in PHASES if differences[p]["p999"] > 0],
                observed_checks_passed=not issues, issues=issues)


def compare_pair(directory, records, bench, rt):
    a, b = sorted(records, key=lambda row: row["confirmed_mode"])
    check((a["confirmed_mode"], b["confirmed_mode"]) == ("isolated", "shared")
          and a["editors"] == b["editors"], "Несогласованная пара")
    rate, block = bench.current.RATE, bench.current.BLOCK
    x, y = (histogram(directory, row, bench) for row in (a, b))
    # Same baseline fence as rt_compare.compare_pair. Its full trial contract needs DAW evidence.
    q3 = rt.quantile(x, 750)
    fence = q3 + max(3 * (q3 - rt.quantile(x, 250)), block * 10**7 // rate)
    sides = []
    for row, raw in ((a, x), (b, y)):
        stats = rt.statistics(raw, fence)
        check(stats["deadline_misses"] == row["deadline_misses"] and
              all(rt.quantile(raw, rank) == row["finish_ns"][k] for k, rank in bench.series.QUANTILES.items()),
              "Повторный расчёт по гистограмме не совпадает")
        sides.append(dict(row, outliers=stats["outliers"], xruns=raw["xruns"], dropped=raw["dropped"]))
    return dict(order="AB" if records[0] is a else "BA", A=sides[0], B=sides[1],
                outlier_fence_ns=fence, **screen(*sides, rate, block))


def cohort(directory, rows, bench, rt):
    count, rate, block = bench.current.CYCLES, bench.current.RATE, bench.current.BLOCK
    group = bench.series.group(block, count, rows, pss_enabled=True, take_snapshot=True)
    pairs = [compare_pair(directory, rows[i:i+2], bench, rt) for i in range(0, len(rows), 2)]
    minimum = max(rt.MIN_CYCLES, (rate * rt.MIN_SECONDS + block - 1) // block)
    issues = set(group["limitations"])
    if len(pairs) < rt.MIN_PAIRS:
        issues.add("few_pairs")
    if count < minimum:
        issues.add("duration")
    for pair in pairs:
        issues.update(pair["issues"])
    return dict(AB=group["AB"], BA=group["BA"], pairs=pairs, minimum_cycles=minimum,
                failed_pairs=sum(not p["observed_checks_passed"] for p in pairs),
                seconds_per_run=count * block / rate, issues=sorted(issues),
                p999_regressed=any(p["p999_regressions"] for p in pairs),
                all_pairs_save_memory=all(p["memory_gain"] for p in pairs),
                median_delta=group["median_paired_delta_shared_minus_isolated"])


def assess(directory, pin=LONG_1):
    check(re.fullmatch("[0-9a-f]{64}", pin), "Нужен подтверждённый SHA-256 отчёта")
    check(directory.absolute() == directory.resolve() and directory.is_dir(), "Нужен каталог без ссылок")
    bench, rt = readers()
    series = bench.series
    path = directory / "report.json"
    payload = series.read(path)
    check(sha(payload) == pin, "Не совпал SHA-256 отчёта")
    report = series.decode(payload)
    series.match(report, dict(cycles=bench.current.CYCLES, source_sha256=SOURCE, host_sha256=HOST))
    rate, block = bench.current.RATE, bench.current.BLOCK
    control = report["control"]
    series.match(control, dict(case=[rate, block, 4, 128], pcm_sha256=series.reference(block, 128)["pcm_sha256"]))
    series.scheduler(control["policy"])
    series.number(control["p99_finish_ns"], 1)
    series.number(control["late"])
    rows = bench.verify(directory)
    check(bench.current.encode(rows) == bench.current.encode(report["runs"]), "Изменились прогоны")
    check(len(rows) == 8 and len({r["raw_sha256"] for r in rows}) == 8, "Нужны восемь независимых прогонов")
    groups = {}
    for gui, editors in (("closed", 0), ("open", 4)):
        subset = [row for row in rows if row["editors"] == editors]
        check(len(subset) == 4, "Нужны две пары на режим GUI")
        groups[gui] = cohort(directory, subset, bench, rt)
    check(sha(series.read(path)) == pin, "Отчёт изменился во время проверки")
    failures = {issue for group in groups.values() for issue in group["issues"]}
    if control["late"]:
        failures.add("native_control_late")
    if any(group["p999_regressed"] for group in groups.values()):
        failures.add("p999_veto")
    # These are observations of four instances of ONE module, never project proofs.
    rejected = any(group["failed_pairs"] for group in groups.values()) or control["late"]
    identity = {key: report[key] for key in ("version", "runtime_sha256", "fixture_sha256", "host_sha256",
                                              "source_sha256", "editor_source_sha256")}
    return dict(schema_version=1, decision="blocked", auto_grouping_allowed=False, public_use_allowed=False,
                measured_verdict="reject" if rejected else "insufficient",
                project_evidence=False, scope="ClickProbe.dll", module_count=1, instances=4,
                report_sha256=pin, identity=identity, sample_rate=rate, block_size=block, cycles=report["cycles"],
                conditions=groups, control=control, required_pairs_per_gui=rt.MIN_PAIRS,
                required_seconds=rt.MIN_SECONDS, measurement_failures=sorted(failures), missing=GAPS)


def explain(result):
    print("ОБЪЕДИНЕНИЕ ЗАПРЕЩЕНО. ClickProbe.dll × 4, yabridge", result["identity"]["version"])
    print("A — отдельные хосты, B — общий. Положительное время B − A означает замедление.")
    for gui, group in result["conditions"].items():
        label = "окна закрыты" if gui == "closed" else "открыты четыре окна"
        print(f'{label}, пар {len(group["pairs"])}/{result["required_pairs_per_gui"]}, '
              f'{group["seconds_per_run"]:.3f}/{result["required_seconds"]} с на сторону. '
              f'Не прошли проверки в {group["failed_pairs"]} парах.')
        for pair in group["pairs"]:
            a, b, delta = pair["A"], pair["B"], pair["delta"]
            verdict = "ЗАПРЕТ по p99,9" if pair["p999_regressions"] else "роста p99,9 нет"
            print(f'  {pair["order"]}  {a["name"]} → {b["name"]}. Пик PSS хостов '
                  f'{a["hosts_pss_peak_kib"]} → {b["hosts_pss_peak_kib"]} КиБ. '
                  f'Пропуски срока A/B {a["deadline_misses"]}/{b["deadline_misses"]}.')
            print("    Δ p99,9 цикла / обработки / пробуждения, мкс",
                  " / ".join(f'{delta[k]["p999"]/1000:+.3f}' for k in PHASES), "—", verdict)
            if delta["processing_ns"]["max"] > 0:
                print(f'    Максимум обработки вырос на {delta["processing_ns"]["max"]/1000:.3f} мкс.')
        print(f'  Медиана парных разностей p99,9 цикла '
              f'{group["median_delta"]["finish_p999_ns"]/1000:+.3f} мкс.')
    if {"caller_rt", "bridge_rt"}.intersection(result["measurement_failures"]):
        print("Режим реального времени для вызывающего потока и моста полностью не подтверждён.")
    if "p999_veto" in result["measurement_failures"]:
        print("Экономия памяти не отменяет роста редких задержек хотя бы в одной паре.")
    for note in result["missing"].values():
        print("•", note)


def main(argv=None):
    cli = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    cli.add_argument("directory", type=Path)
    cli.add_argument("--report-sha256", default=LONG_1, help="заранее проверенный отпечаток такой же серии")
    cli.add_argument("--json", action="store_true")
    args = cli.parse_args(argv)
    try:
        result = assess(args.directory, args.report_sha256)
    except (OSError, ValueError, TypeError, KeyError, IndexError, AttributeError, ImportError, RecursionError) as exc:
        cli.error(f"Нет допуска. {exc}")
    if args.json:
        print(json.dumps(result, sort_keys=True, ensure_ascii=False, allow_nan=False))
    else:
        explain(result)
    return 1


if __name__ == "__main__":
    sys.exit(main())
