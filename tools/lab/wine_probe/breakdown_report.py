#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Проверка локального отчёта breakdown.py без запуска программ."""
import argparse
from collections import Counter
import importlib.util
import json
from pathlib import Path
from statistics import median
import sys

spec = importlib.util.spec_from_file_location("probe", Path(__file__).with_name("breakdown.py"))
probe = importlib.util.module_from_spec(spec)
spec.loader.exec_module(probe)
check = probe.check
PCM = "0b62dd5208e51a1bb9b28ba9b9a2d2ffb7c1ffeb4b810dc689b0ff399e95efe3"
STATE = "6e5266036b5a2f36b23d00e6b19b055e3a48cb90b8c6993db6ed1b9e33707d2f"
LIMITS = [
    "Цепочка выполняется без пауз. Здесь нельзя оценить аппаратные xrun или сроки DAW.",
    "Четыре вызова Gain измеряются вместе. Блок 128 кадров. Сон между блоками отсутствует.",
    "Часы Linux и Windows различаются. Калибровка показана отдельно и не вычитается.",
    "CPU хоста моста включает Wine, yabridge и сам Gain. По этим данным нельзя отделить их внутри процесса.",
    "Группы с суффиксом hint основаны на кратких метках потока. Точная роль не установлена.",
    "Счётчики относятся к интервалу между снимками, включая синхронизацию и проверку сигнала.",
    "Пропуски или изменение состава оставляют лишь частичные оценки затрат.",
]


def unique(pairs):
    result = dict(pairs)
    check(len(result) == len(pairs), "Повтор ключа JSON")
    return result


def read(path):
    check(probe.runner.regular(path).st_size <= 8 * 1024**2, "Превышен размер файла")
    return path.read_bytes()


def audio(data):
    check(data["pcm_17_banks_sha256"] == PCM and data["restored_sha256"] == STATE, "Ошибка эталона")
    hz = probe.natural(data["clock_hz"])
    check(0 < hz <= 10**11, "Неверная частота")
    ticks = []
    for value, n in data["timing_histogram_ticks"]:
        check(probe.natural(value) < hz*150 and (not ticks or ticks[-1] < value), "Неверная гистограмма")
        check(0 < probe.natural(n) <= probe.CYCLES - len(ticks), "Неверный размер гистограммы")
        ticks.extend([value] * n)
    check(len(ticks) == probe.CYCLES and sum(ticks) > 0 and ticks.count(0) == data["zero_ticks"],
          "Неполная гистограмма")
    check(probe.timing(ticks, hz) == data["chain_ns"], "Ошибка квантилей")
    check(sum(ticks) * 10**9 // hz <= probe.natural(data["wall_ns"]) <= 150*10**9, "Ошибка времени")
    cost = [probe.natural(data["clock_pair_ns"][k]) for k in ("p50", "p99", "p999", "max")]
    check(cost == sorted(cost), "Ошибка калибровки")


def analyze(path):
    path = path / "report.json" if path.is_dir() else path
    data = json.loads(read(path), object_pairs_hook=unique)
    expected = {"schema": "lab-breakdown-v1", "executed": True, "runtime_files": 1808,
                "runtime_sha256": probe.runner.MANIFEST_SHA, "runner_sha256": probe.RUNNER,
                "gain_sha256": probe.runner.GAIN_SHA, "source_sha256": probe.SOURCE,
                "observer_sha256": probe.OBSERVER, "fixture_sha256": probe.PINNED,
                "xvfb_sha256": probe.runner.XVFB_SHA, "cycles": probe.CYCLES, "block_size": 128,
                "instances": 4, "sample_rate": 48000}
    for key, value in expected.items():
        check(type(data[key]) is type(value) and data[key] == value, f"Непроверенное поле {key}")
    audio(data["native_control"])
    runs = data["runs"]
    order = [row["mode"] for row in runs]
    check(order == data["sequence"] and any(order == probe.sequence(m, rounds)
          for m in ("all", *probe.MODES) for rounds in (1, 2, 3)), "Неверная последовательность")
    for i, row in enumerate(runs, 1):
        mode = row["mode"]
        stem = path.parent / f"{i:02d}-{mode}"
        check(row == json.loads(read(stem.with_suffix(".json")), object_pairs_hook=unique), "Разные данные")
        audio(row)
        check(row["issues"] == probe.validate(row["observation"], mode), "Не совпали ограничения")
        if mode in probe.runner.HOSTING:
            log = read(stem.with_suffix(".log")).decode(errors="replace")
            check(probe.runner.verify_mode(log, mode) == row["hosting"], "Не совпал режим моста")
    return runs


def remaining(phase, interval):
    """Unmatched task counts. A changed label or policy can contribute on both sides."""
    counts = Counter()
    for role, hint, _policy, _priority, _nice, count in phase["policies"]:
        counts[role, hint] += count
    for role, hint, stable, *_ in interval["groups"]:
        counts[role, hint] -= stable
    return ", ".join(f"{r}.{h} × {n}" for (r, h), n in sorted(counts.items()) if n) or "—"


def markdown(rows):
    lines = ["# Сравнение Linux, Wine и yabridge", "",
             "Время обработки цепочки в наносекундах. Сопоставлены 17 стереоблоков и сохранённые значения Gain.",
             "", "| № | Режим | Частота часов, Гц | Пара чтений p50 | p50 | p99 | p99,9 | Макс. | Нулевых |",
             "|---:|---|---:|---:|---:|---:|---:|---:|---:|"]
    tasks = ["", "## Изменение счётчиков за 8192 блока", "",
             "| № | Процесс | Группа | Потоков | CPU, нс | Ожидание CPU, нс | Кванты | Такты user / kernel |",
             "|---:|---|---|---:|---:|---:|---:|---:|"]
    changes = ["", "## Состав потоков", "",
               "| № | Этап | Исчезло | Появилось | Изменилось | Без пары в начале | Без пары в конце |",
               "|---:|---|---:|---:|---:|---|---|"]
    notes = []
    for index, row in enumerate(rows, 1):
        obs = row["observation"]
        times = row["chain_ns"]
        lines.append(f"| {index} | {row['mode']} | {row['clock_hz']} | {row['clock_pair_ns']['p50']} | "
                     f"{times['p50']} | {times['p99']} | {times['p999']} | {times['max']} | {row['zero_ticks']} |")
        for role, hint, n, user, kernel, coverage, run, wait, slices in obs["work"]["groups"]:
            metric = f"{run} | {wait or '—'} | {slices}" if coverage == n else "— | — | —"
            tasks.append(f"| {index} | {role} | {hint} | {n} | {metric} | {user} / {kernel} |")
        for i, stage in enumerate(("warmup", "work")):
            d = obs[stage]
            start, end = obs["phases"][i:i+2]
            begin = remaining(start, d)
            finish = remaining(end, d)
            if d["appeared"] or d["disappeared"] or d["changed"] or start["missed"] or end["missed"]:
                title = "Прогрев" if i == 0 else "Обработка"
                changes.append(f"| {index} | {title} | {d['disappeared']} | {d['appeared']} | "
                               f"{d['changed']} | {begin} | {finish} |")
        if row["issues"]:
            notes.append(f"- Запуск {index} — " + ", ".join(row["issues"]) + ".")
    lines += ["", "## Медианы по прогонам", "",
              "| Режим | Запусков | Медиана p50, нс | Медиана p99,9, нс |",
              "|---|---:|---:|---:|"]
    for mode in probe.MODES:
        group = [r["chain_ns"] for r in rows if r["mode"] == mode]
        if group:
            lines.append(f"| {mode} | {len(group)} | {median(g['p50'] for g in group)} | "
                         f"{median(g['p999'] for g in group)} |")
    if len(changes) > 5:
        lines += changes + ["", "Показаны только интервалы с изменениями или пропусками. "
                            "Изменившийся поток учтён с обеих сторон. Возможны пропуски при обходе."]
    lines += tasks + ["", "Прочерк означает, что полные счётчики или ненулевое ожидание не подтверждены.",
                      "", "## Ограничения", ""] + notes + ["- " + v for v in LIMITS]
    return "\n".join(lines) + "\n"


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    cli.add_argument("report", type=Path)
    cli.add_argument("--out", type=Path, help="новый файл Markdown")
    args = cli.parse_args()
    try:
        text = markdown(analyze(args.report))
        if args.out:
            with args.out.open("x", encoding="utf-8") as file:
                file.write(text)
        print(text, end="")
    except (AttributeError, OSError, TypeError, ValueError, KeyError, IndexError) as error:
        sys.exit(f"Проверка не прошла. {error}")
