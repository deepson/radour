#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Проверка одной серии gtk_stop.py или сравнение двух (A, B).

python3 -B gtk_stop_report.py gtk_stop_baseline.csv новая.csv --regions 1000 10000
python3 -B gtk_stop_report.py --self-test

Для серий с записью ищет соседний *.exit.csv, для times.csv также
проверяет exit.csv в том же каталоге. Принимает и отдельный CSV выхода.
Знак изменения соответствует B минус A. Нулевой проход служит прогревом.
"""
import argparse
import csv
from pathlib import Path
from statistics import median
import tempfile

from gtk_stop import COLUMNS, EXIT_COLUMNS

METRICS = ("Контроль до записи", "Space → .pending", ".pending → клавиша",
           "Клавиша → кнопка", "Space → кнопка")


def number(text):
    if not text.isascii() or not text.isdecimal() or len(text) > 18:
        raise ValueError(f"ожидалось целое неотрицательное число, получено {text!r}")
    return int(text)


def read(path):
    runs, quits = {}, {}
    with path.open(encoding="utf-8", newline="") as fp:
        rows = csv.reader(fp, strict=True)
        header = tuple(next(rows, ()))
        if header not in (COLUMNS, EXIT_COLUMNS):
            raise ValueError(f"{path} — неизвестные столбцы")
        previous = None
        for fields in rows:
            def check(ok, message):
                if not ok:
                    raise ValueError(f"{path}, строка {rows.line_num} — {message}")

            check(len(fields) == len(header), "число столбцов")
            initial = number(fields[0])
            check(1 <= initial <= 10000, "initial вне диапазона")
            if header == COLUMNS:
                trial, after, base, pending, key, visible, total = map(number, fields[1:])
                check(initial == previous or initial not in runs, "разрыв серии")
                previous = initial
                batch = runs.setdefault(initial, [])
                check(trial == len(batch) and trial <= 10, "нарушен порядок trial")
                check(after == initial + trial + 1, "неверное regions_after")
                check(min(base, pending, visible) > 0, "нулевой интервал")
                # gtk_stop floors three intervals and their total independently.
                check(0 <= total - (pending + key + visible) <= 2, "не сходится сумма фаз")
                batch.append((base, pending, key, visible, total))
            else:
                takes, config, elapsed, observed, status, code = fields[1:]
                takes, observed = number(takes), number(observed)
                check(initial not in quits, "повтор выхода")
                check(takes == 0 or 2 <= takes <= 11, "неверное takes")
                check(not config or number(config) <= observed, "config позднее выхода")
                if status == "timeout":
                    check(not elapsed and not code, "таймаут с результатом выхода")
                    result = f"таймаут ≥ {observed / 1000:.3f}"
                else:
                    check(number(elapsed) == observed, "quit_exit_us и observed_us различаются")
                    check((status == "ok" and code == "0") or
                          (status == "error" and number(code.removeprefix("-")) > 0),
                          "несогласованные status и returncode")
                    result = f"{observed / 1000:.3f}" + (f" (ошибка {code})" if status == "error" else "")
                quits[initial] = (takes, f"{number(config) / 1000:.3f}" if config else "—", result)
    sizes = {len(batch) for batch in runs.values()} or {r[0] for r in quits.values()}
    if len(sizes) != 1 or 1 in sizes:
        raise ValueError(f"{path} — нет измерений или различается число повторов")
    return runs, quits


def series(path):
    runs, quits = read(path)
    if runs:
        companion = path.with_suffix(".exit.csv")
        if path.name == "times.csv" and not companion.exists():
            companion = path.with_name("exit.csv")
        if companion.exists():
            _, quits = read(companion)
            if {k: len(v) for k, v in runs.items()} != {k: v[0] for k, v in quits.items()}:
                raise ValueError(f"{companion} — выход не соответствует сериям и числу захватов")
    return runs, quits


def report(paths, regions=None):
    data = [series(p) for p in paths]
    first, exits = data[0]
    counts = set(regions or (first or exits))
    for runs, quits in data:
        available = (runs or quits).keys()
        if bool(runs) != bool(first) or not counts <= available:
            raise ValueError("Разные типы серий или отсутствуют выбранные размеры")
        if not regions and counts != available:
            raise ValueError("Размеры различаются, укажите общие значения через --regions")
        for n in counts:
            if runs and len(runs[n]) != len(first[n]):
                raise ValueError(f"{n} — число повторов различается")
            if not runs and quits[n][0] != exits[n][0]:
                raise ValueError(f"{n} — число захватов различается")

    lines = [f"{label} — {path}" + ("" if quits else " (нет данных выхода)")
             for label, path, (_, quits) in zip("AB", paths, data)]
    if first:
        header = "| Регионов | Без прогрева, n | Этап | A p50 / max, мс |"
        if len(data) == 2:
            header += " B p50 / max, мс | Δ p50, мс | Δ p50, % |"
        lines += ["", header, "|" + "---|" * (header.count("|") - 1)]
        for n in sorted(counts):
            for i, label in enumerate(METRICS):
                row = f"| {n} | {len(first[n])-1} | {label} |"
                values = [[r[i] for r in runs[n][1:]] for runs, _ in data]
                for group in values:
                    row += f" {median(group)/1000:.4f} / {max(group)/1000:.3f} |"
                if len(values) == 2:
                    a, b = map(median, values)
                    delta = f"{100 * (b-a) / a:+.2f}" if a else "—"
                    row += f" {(b-a)/1000:+.4f} | {delta} |"
                lines.append(row)
    if any(quits for _, quits in data):
        lines += ["", "| Серия | Регионов | Захватов | Ctrl+Q → config, мс | Ctrl+Q → выход, мс |",
                  "|---|---|---|---|---|"]
        for label, (_, quits) in zip("AB", data):
            for n in sorted(counts & quits.keys()):
                takes, config, outcome = quits[n]
                lines.append(f"| {label} | {n} | {takes} | {config} | {outcome} |")
    return "\n".join(lines)


def self_test():
    with tempfile.TemporaryDirectory() as tmp:
        a, b = (Path(tmp) / name for name in ("a.csv", "b.csv"))
        side = b.with_suffix(".exit.csv")
        rows = ",".join(COLUMNS) + "\n10,0,11,1,99999,0,1,100000\n10,1,12,1,1000,1,9,1012\n10,2,13,1,2000,1,9,2010\n"
        exit_rows = ",".join(EXIT_COLUMNS) + "\n10,3,200,3000,3000,ok,0\n"
        a.write_text(rows)
        b.write_text(rows.replace("1000,1,9,1012", "500,1,9,512"))
        side.write_text(exit_rows)
        text = report([a, b])
        if "1.5110 / 2.010" not in text or "-0.2500" not in text or "0.200 | 3.000" not in text:
            raise AssertionError(text)
        for old, new in ((",0,11", ",1,11"), (",2,13", ",1,13"), (",2,13", ",2,14"),
                         ("1012", "1013"), ("2010", "2009"), ("99999", "-1"),
                         ("10,3,200", "10,2,200"), ("ok,0", "ok,1"), ("ok,0", "timeout,")):
            a.write_text(rows.replace(old, new))
            side.write_text(exit_rows.replace(old, new))
            try:
                report([a, b])
            except ValueError:
                continue
            raise AssertionError((old, new))
        side.write_text(exit_rows.replace("3000,3000,ok,0", ",3000,timeout,"))
        if "таймаут ≥ 3.000" not in report([b]):
            raise AssertionError("timeout")
        side.write_text(exit_rows)
        a.write_text(rows.rsplit("10,2,", 1)[0])
        try:
            report([a, b])
        except ValueError:
            pass
        else:
            raise AssertionError("different repeat counts")
    print("PASS  CSV, прогрев, сумма фаз, медиана, сравнение и выход")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("csv", type=Path, nargs="*")
    parser.add_argument("--regions", nargs="+", type=int)
    parser.add_argument("--self-test", action="store_true")
    args = parser.parse_args()
    if args.self_test:
        self_test()
    elif len(args.csv) in (1, 2):
        try:
            print(report(args.csv, args.regions))
        except (ValueError, OSError, csv.Error) as exc:
            parser.error(str(exc))
    else:
        parser.error("Укажите один или два CSV")
