#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Разбор снимков планировщика Lab Gain и контроль нагрузки опроса PSS."""
import argparse
from collections import Counter, defaultdict
import hashlib
import importlib.util
import json
from pathlib import Path
from statistics import median
import sys

spec = importlib.util.spec_from_file_location("series", Path(__file__).with_name("series.py"))
series = importlib.util.module_from_spec(spec)
spec.loader.exec_module(series)

RT = {"FIFO", "RR", "DEADLINE"}
UNRESOLVED = {"unknown", "EXT"}
ROLES = {"loader": "Загрузчик", "hosts": "Хосты"}
MODES = {"isolated": "A", "shared": "B"}
METRICS = {"wake": "Пробуждение", "processing": "Обработка", "finish": "Завершение"}
LIMITS = [
    "Только вызывающий поток Linux известен по роли во время измерения. Его политика проверяется на двух границах.",
    "Снимок после прогрева группирует потоки по процессам загрузчика и хостов. Имена, PID и TID отсутствуют. "
    "Связать группу с конкретным аудиопотоком или экземпляром плагина нельзя.",
    "К RT здесь отнесены FIFO, RR и DEADLINE. Для EXT и неизвестных политик вывод об RT не делается. "
    "Флаг realtime из журнала yabridge относится к загрузке и не заменяет снимок.",
    "Разброс длительности определён как p99,9 минус p50. Это не интервалы между соседними вызовами. "
    "Квантили разных этапов нельзя складывать или использовать для атрибуции отдельной просрочки.",
    "Сроки рассчитаны по всем блокам теста без реального аудиоустройства. Аппаратные xrun неизвестны.",
    "Разница с опросом и без него описывает отдельные запуски. На них также влияет фоновая нагрузка. "
    "Вывод о причинности и автоматический выбор размещения исключены.",
]


def role_evidence(snapshot, role, mode):
    """Bound the number of RT-bearing processes when identities were intentionally not retained."""
    if snapshot is None:
        return None
    data = snapshot[role]
    groups = data["groups"]
    count = data["processes"]
    threads = sum(g["threads"] for g in groups)
    rt = sum(g["threads"] for g in groups if g["policy"] in RT)
    unknown = sum(g["threads"] for g in groups if g["policy"] in UNRESOLVED)
    issues = []
    if data["missed"]:
        issues.append("Пропуски чтения задач")
    if role == "hosts":
        if snapshot["unreadable_maps"]:
            issues.append("Не все карты памяти доступны")
        if count != (4 if mode == "isolated" else 1):
            issues.append("Число хостов отличается от ожидаемого")
    if unknown:
        issues.append("Неизвестный класс планирования")
    bounds = None
    if not issues:
        # Every fully observed process must have at least one thread.
        # At most threads-rt processes can have no RT thread at all.
        bounds = [max(int(rt > 0), count - (threads - rt)), min(rt, count)]
    return {"processes": count, "threads": threads, "rt_threads": rt, "unknown_threads": unknown,
            "rt_process_range": bounds, "groups": groups, "limitations": issues}


def timing(stats):
    if not stats:
        return None
    return {"p50": stats["p50"], "p99": stats["p99"], "p999": stats["p999"], "max": stats["max"],
            "spread": stats["p999"] - stats["p50"]}


def analyze_run(row, path, budget):
    # series generates the fixed sidecar name, independently checks its contents
    # and recomputes finish statistics. Re-read only to include the wake summary.
    root = path if path.is_dir() else path.parent
    data = series.read(root / row["file"])
    series.check(hashlib.sha256(data).hexdigest() == row["raw_sha256"], "После сверки изменился файл измерения")
    raw = series.decode(series.unpack(data, row["file"].endswith(".gz")))
    snapshot = row.get("thread_snapshot")
    roles = {role: role_evidence(snapshot, role, row["confirmed_mode"]) for role in ROLES}
    before, after = row["scheduler_before"], row["scheduler_after"]
    limitations = []
    if before != after:
        limitations.append("Условия вызывающего потока отличаются на границах")
    if snapshot is None:
        limitations.append("Нет снимка потоков")
    else:
        for role, status in roles.items():
            limitations.extend(f"{ROLES[role]} — {note.lower()}" for note in status["limitations"])
        # The calling thread belongs to the loader. Do not add its count twice.
        if not any((g["raw_policy"], g["priority"], g["nice"]) ==
                   (before["raw_policy"] & ~0x40000000, before["priority"], before["nice"])
                   for g in roles["loader"]["groups"]):
            limitations.append("Параметры вызывающего потока при старте отсутствуют в снимке загрузчика")
    if "wake" not in raw or not row["processing_ns"]:
        limitations.append("Нет статистики одного из этапов")
    if len(row["reported_realtime"]) != 1 or "unknown" in row["reported_realtime"]:
        limitations.append("Флаги realtime при загрузке неизвестны или неоднородны")
    return {"report": row["report"], "pair": row["pair"], "position": row["order"],
            "mode": row["confirmed_mode"], "caller_before": before, "caller_after": after,
            "caller_rt_at_both_boundaries": (before["policy"] in RT and after["policy"] in RT),
            "realtime_log": row["reported_realtime"], "roles": roles, "limitations": limitations,
            "timing_ns": {"wake": timing(raw.get("wake")), "processing": timing(row["processing_ns"]),
                          "finish": timing(row["finish_ns"])},
            "deadline_misses": row["deadline_misses"], "min_slack_ns": budget - row["finish_ns"]["max"],
            "p999_slack_ns": budget - row["finish_ns"]["p999"]}


def profile(row):
    # Match the order slot and the observed policy mix, independently of any IDs.
    return json.dumps([row[k] for k in ("position", "caller_before", "caller_after", "roles", "realtime_log")],
                      sort_keys=True)


def controls(groups):
    buckets = defaultdict(dict)
    for g in groups:
        key = g["build_sha256"], g["block_size"], g["cycles"], g["thread_snapshot"]
        buckets[key][g["pss"]] = g
    comparisons = []
    for (build, block, cycles, snapshot), pair in buckets.items():
        for mode in MODES:
            reasons = []
            deltas = None
            if len(pair) != 2:
                reasons.append("Нет второй серии с той же сборкой, длительностью, блоком и настройкой снимка")
            elif not snapshot:
                reasons.append("Нет снимков для сопоставления политик")
            else:
                off, on = pair[False], pair[True]
                a, b = ([r for r in grp["runs"] if r["mode"] == mode] for grp in (off, on))
                if any(r["limitations"] for r in a + b):
                    reasons.append("Неполные данные или изменившиеся условия измерения")
                if Counter(map(profile, a)) != Counter(map(profile, b)):
                    reasons.append("Различаются порядок, число прогонов или профили потоков")
                if {"hosts", "pss", "sparse_pss"} & on["limitations"].keys():
                    reasons.append("Недостаточно данных при включённом опросе")
                if not off["scheduler_constant"] or not on["scheduler_constant"]:
                    reasons.append("Параметры вызывающего потока менялись")
                if not reasons:
                    deltas = {}
                    for stage in METRICS:
                        for metric in ("p999", "spread"):
                            x, y = (median(r["timing_ns"][stage][metric] for r in runs) for runs in (a, b))
                            deltas[f"{stage}_{metric}_ns"] = y - x
                    deltas["misses"] = sum(r["deadline_misses"] for r in b) - sum(r["deadline_misses"] for r in a)
            comparisons.append({"build_sha256": build, "block_size": block, "cycles": cycles,
                                "thread_snapshot": snapshot, "mode": mode, "excluded": reasons,
                                "on_minus_off": deltas})
    return comparisons


def analyze(paths):
    verified = series.analyze(paths)
    groups = []
    for g in verified["groups"]:
        runs = [analyze_run(row, paths[row["report"] - 1], g["budget_floor_ns"]) for row in g["runs"]]
        summary = {k: g[k] for k in ("build_sha256", "block_size", "cycles", "budget_floor_ns",
                                      "timing_sample_sufficient", "scheduler_constant", "limitations")}
        groups.append({**summary, **g["observation"], "runs": runs,
                       "deadline_misses": sum(row["deadline_misses"] for row in runs),
                       "total_blocks": len(runs) * g["cycles"],
                       "min_slack_ns": min(row["min_slack_ns"] for row in runs)})
    return {"schema": "lab-gain-scheduler-v1", "sample_rate": verified["sample_rate"],
            "reports": [r["report_sha256"] for r in verified["inputs"]],
            "auto_grouping_allowed": False, "limitations": LIMITS,
            "groups": groups, "observation_control": controls(groups)}


def describe(g):
    return f"{g['build_sha256'][:10]} · блок {g['block_size']} · {g['cycles']} циклов"


def distribution(role):
    if role is None:
        return "—"
    return ", ".join(f"{r['threads']} × {r['policy']} ({r['priority']}, {r['nice']})"
                     for r in role["groups"]) or "—"


def interval(bounds):
    if bounds is None:
        return "—"
    return str(bounds[0]) if bounds[0] == bounds[1] else f"{bounds[0]}–{bounds[1]}"


def caller_status(policy):
    if policy in UNRESOLVED:
        return "—"
    return "1 / 1" if policy in RT else "0 / 1"


def markdown(data):
    lines = ["# Политики потоков и задержки Lab Gain", "",
             "A — четыре отдельных хоста, B — общая группа. Время в наносекундах. "
             "Доля RT указана по прочитанным потокам. Диапазон процессов показывает, "
             "у скольких процессов мог быть хотя бы один поток с RT. Прочерк означает отсутствие оценки.", ""]
    for g in data["groups"]:
        obs = ("с PSS" if g["pss"] else "без PSS") + (" · со снимком" if g["thread_snapshot"] else " · без снимка")
        lines += [f"## {describe(g)} · {obs}", "",
                  f"Срок превышен в {g['deadline_misses']} из {g['total_blocks']} блоков. "
                  f"Минимальный запас {g['min_slack_ns']} нс при бюджете {g['budget_floor_ns']} нс с округлением вниз.", "",
                  "| Отчёт / пара / запуск | Режим | Роль | Потоков RT | Процессов с RT | Число × политика (приоритет, nice) |",
                  "|---|---|---|---:|---:|---|"]
        times = ["", "| Отчёт / пара / запуск | Режим | Этап | p50 | p99 | p99,9 | Макс. | Разброс | Мин. запас | Просрочено |",
                 "|---|---|---|---:|---:|---:|---:|---:|---:|---:|"]
        notes = []
        for r in g["runs"]:
            key = f"{r['report']} / {r['pair']} / {r['position']}"
            prefix = f"| {key} | {MODES[r['mode']]} |"
            before, after = r["caller_before"], r["caller_after"]
            caller = f"{before['policy']} ({before['priority']}, {before['nice']})"
            if before != after:
                caller += f" → {after['policy']} ({after['priority']}, {after['nice']})"
            ratio = caller_status(before["policy"])
            if before["policy"] != after["policy"]:
                ratio += " → " + caller_status(after["policy"])
            lines.append(f"{prefix} Вызывающий поток | {ratio} | — | {caller} |")
            for role, title in ROLES.items():
                sample = r["roles"][role]
                ratio = f"{sample['rt_threads']} / {sample['threads']}" if sample and sample["threads"] else "—"
                bounds = interval(sample["rt_process_range"]) if sample else "—"
                lines.append(f"{prefix} {title} | {ratio} | {bounds} | {distribution(sample)} |")
            for stage, title in METRICS.items():
                stats = r["timing_ns"][stage] or {}
                values = " | ".join(series.fmt(stats.get(k)) for k in ("p50", "p99", "p999", "max", "spread"))
                result = f"{r['min_slack_ns']} | {r['deadline_misses']}" if stage == "finish" else "— | —"
                times.append(f"{prefix} {title} | {values} | {result} |")
            if r["limitations"]:
                notes.append(f"- {key} — " + ". ".join(r["limitations"]) + ".")
        lines += times + [""] + notes + ["- " + v for v in g["limitations"].values()] + [""]
    lines += ["## Контроль опроса PSS", "",
              "С опросом минус без него. Для времени сравниваются медианы по прогонам, для просрочек — суммы.",
              "", "| Условия | Режим | p99,9 пробуждения | p99,9 обработки | p99,9 завершения | "
              "Разброс завершения | Просрочки | Причины исключения |",
              "|---|---|---:|---:|---:|---:|---:|---|"]
    for c in data["observation_control"]:
        fields = ("wake_p999_ns", "processing_p999_ns", "finish_p999_ns", "finish_spread_ns", "misses")
        values = " | ".join(series.fmt((c["on_minus_off"] or {}).get(name)) for name in fields)
        label = "со снимком" if c["thread_snapshot"] else "без снимка"
        reason = ". ".join(c["excluded"]) or "—"
        lines.append(f"| {describe(c)} · {label} | {MODES[c['mode']]} | {values} | {reason} |")
    lines += ["", "## Ограничения", ""] + ["- " + s for s in data["limitations"]]
    return "\n".join(lines) + "\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("reports", type=Path, nargs="+", help="каталог runner или его report.json")
    parser.add_argument("--out", type=Path, help="новый каталог для sched-report.md и sched-report.json")
    parser.add_argument("--format", choices=("markdown", "json"), default="markdown")
    args = parser.parse_args()
    result = analyze(args.reports)
    text = markdown(result)
    payload = json.dumps(result, indent=2, ensure_ascii=False) + "\n"
    if args.out:
        args.out.mkdir(mode=0o700)
        (args.out / "sched-report.md").write_text(text, encoding="utf-8")
        (args.out / "sched-report.json").write_text(payload, encoding="utf-8")
    print(payload if args.format == "json" else text, end="")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, TypeError, IndexError, KeyError, AttributeError, RecursionError) as error:
        sys.exit(f"Ошибка проверки политик. {error}")
