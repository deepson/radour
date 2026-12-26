#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Серии измерений GTK после остановки записи на Dummy.

Команды для запуска из корня дерева исходников с Xvfb, XTest и bubblewrap
  python3 -B tools/lab/perf/gtk_stop_series.py /tmp/series --studio local/Studio --limit 2
  python3 -B tools/lab/perf/gtk_stop_series.py /tmp/series --studio local/Studio
  python3 -B tools/lab/perf/gtk_stop_series.py /tmp/series --report

Первый вызов запускает два окна последовательно. Второй завершает план.
Повторите команду с теми же параметрами после Ctrl+C или ошибки.
--limit ограничивает число новых окон за вызов. Для короткой серии можно
задать --launches 2 --repeats 3. Не обновляйте установку во время замера.

Каждый запуск gtk_stop.py получает новую синтетическую сессию и свой Xvfb.
На каждый размер по умолчанию приходится 10 запусков по 1 прогреву и 10
рабочих записей. Внутри запуска записи связаны, каждая добавляет регион.
Учитываются только полностью проверенные запуски с нормальным выходом.
В run-* хранятся times.csv, times.exit.csv и журнал. После сбоя каталог
.partial-* остаётся для диагностики, его строки не входят в статистику.
Отчёт читает только архив, исходная установка ему не нужна.
"""
import argparse
from collections import defaultdict
import csv
import fcntl
import hashlib
import json
import os
from pathlib import Path
from statistics import median
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
sys.dont_write_bytecode = True
sys.path.insert(0, str(HERE))
import gtk_stop_report as report

REGIONS = (10, 100, 1000, 10000)
METRICS = (*report.METRICS, "Ctrl+Q → config", "Ctrl+Q → выход")


def fingerprint(studio):
    """Cover the editor, engine, Dummy and scripts without storing local paths."""
    lib = studio / "lib/ardour9"
    editors = sorted(p for p in lib.glob("ardour-9.[0-9]*") if p.is_file() and os.access(p, os.X_OK))
    if not editors:
        raise ValueError(f"{lib} — не найден редактор")
    files = [studio / "start.sh", *editors, lib / "libardour.so", lib / "libcanvas.so",
             lib / "backends/libdummy_audiobackend.so", HERE / "gtk_stop.py",
             HERE.parent / "test_gui.py", HERE.parent / "make_demo.py", HERE.parent / "test_pcm.py"]
    digest = hashlib.sha256()
    for path in files:
        digest.update(path.name.encode() + b"\0")
        content = hashlib.sha256()
        with path.open("rb") as stream:
            for block in iter(lambda: stream.read(1024 * 1024), b""):
                content.update(block)
        digest.update(content.digest())
    return digest.hexdigest()


def plan(regions, launches, repeats, sha256):
    if (not isinstance(sha256, str) or not regions or any(type(n) is not int or n not in REGIONS for n in regions)
            or len(set(regions)) != len(regions) or type(launches) is not int or not 1 <= launches <= 1000
            or type(repeats) is not int or not 1 <= repeats <= 10 or len(sha256) != 64
            or any(c not in "0123456789abcdef" for c in sha256)):
        raise ValueError("Проверьте размеры, число запусков, повторов и SHA-256")
    return dict(regions=list(regions), launches=launches, repeats=repeats, sha256=sha256)


def jobs(settings):
    # Interleave sizes across launches, so early runs cover all four sizes.
    return {f"run-{i:04d}-{n}": n for i in range(1, settings["launches"] + 1)
            for n in settings["regions"]}


def batch(folder, n, repeats):
    times = folder / "times.csv"
    side = times.with_suffix(".exit.csv")
    if folder.is_symlink() or any(p.is_symlink() or not p.is_file() for p in (times, side)):
        raise ValueError(f"{folder} — нужна пара обычных файлов CSV")
    runs, quits = report.series(times)
    if set(runs) != {n} or len(runs[n]) != repeats + 1 or n not in quits:
        raise ValueError(f"{folder} — данные не соответствуют плану")
    with side.open(encoding="utf-8", newline="") as stream:
        exit_row, = csv.DictReader(stream)
    if exit_row["status"] != "ok":
        raise ValueError(f"{folder} — нештатный выход ({exit_row['status']})")
    # Preserve raw microseconds. One exit per process, not one per take.
    metrics = [list(values) for values in zip(*runs[n][1:])]
    for field in ("quit_config_us", "quit_exit_us"):
        metrics.append([int(exit_row[field])] if exit_row[field] else [])
    return metrics


def completed(root, settings):
    results = {}
    tasks = jobs(settings)
    for folder in sorted(root.glob("run-*")):
        if folder.name not in tasks:
            raise ValueError(f"{folder} — лишний запуск")
        n = tasks[folder.name]
        results[folder.name] = batch(folder, n, settings["repeats"])
    return results


def collect(root, studio, settings, limit=None):
    """Publish a complete pair atomically, never append to a partial launch."""
    root.mkdir(exist_ok=True, mode=0o700)
    fd = os.open(root, os.O_DIRECTORY)
    try:
        # Keep the lease through the child even if the coordinator is killed.
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        manifest = root / "plan.json"
        if manifest.exists():
            if load(root) != settings:
                raise ValueError("План или сборка изменились. Начните серию в другом каталоге")
        else:
            if any(not p.name.startswith(".plan-") for p in root.iterdir()):
                raise ValueError(f"{root} — непустой каталог без плана")
            with tempfile.NamedTemporaryFile("w", dir=root, prefix=".plan-", delete=False) as tmp:
                json.dump(settings, tmp, indent=2)
            Path(tmp.name).rename(manifest)
        done = completed(root, settings)
        missing = [(name, n) for name, n in jobs(settings).items() if name not in done]
        for name, n in missing[:limit]:
            stage = Path(tempfile.mkdtemp(dir=root, prefix=f".partial-{name}-"))
            print(f"{name} · журнал {stage}/run.log", file=sys.stderr, flush=True)
            cmd = [sys.executable, "-B", HERE / "gtk_stop.py", studio, "--regions", str(n),
                   "--repeats", str(settings["repeats"]), "--csv", stage / "times.csv"]
            with (stage / "run.log").open("xb") as log:
                subprocess.run(cmd, check=True, stdout=log, stderr=subprocess.STDOUT, pass_fds=(fd,))
            batch(stage, n, settings["repeats"])
            if fingerprint(studio) != settings["sha256"]:
                raise ValueError("Сборка или стенд изменились во время замера")
            stage.rename(root / name)
    finally:
        os.close(fd)


def load(root):
    data = json.loads((root / "plan.json").read_text(encoding="utf-8"))
    return plan(**data)


def quantiles(values):
    """Median as in gtk_stop_report. Upper percentiles use nearest ranks."""
    data = sorted(values)
    n = len(data)
    if not data:
        return (None,) * 4
    return (median(data) if n >= 2 else None,
            data[(95*n + 99)//100 - 1] if n >= 20 else None,
            data[(99*n + 99)//100 - 1] if n >= 100 else None, data[-1])


def summary(root):
    settings = load(root)
    tasks = jobs(settings)
    data = completed(root, settings)
    partial = len(list(root.glob(".partial-*")))
    totals = defaultdict(lambda: [[] for _ in METRICS])
    counts = defaultdict(int)
    for name, metrics in data.items():
        n = tasks[name]
        counts[n] += 1
        for pool, values in zip(totals[n], metrics, strict=True):
            pool.extend(values)
    state = "Завершено" if len(data) == len(tasks) else "Промежуточный отчёт"
    lines = [f"**{state}** · запусков {len(data)}/{len(tasks)} · рабочих дублей на запуск {settings['repeats']}",
             f"\nSHA-256 редактора, библиотек и стенда `{settings['sha256']}`"]
    if partial:
        lines.append(f"\nНе учтены незавершённые попытки ({partial}). См. каталоги `.partial-*`.")
    lines += ["", "| Регионов | Запусков | Этап | n | p50, мс | p95, мс | p99, мс | max, мс |",
              "|---:|---:|---|---:|---:|---:|---:|---:|"]
    for n in settings["regions"]:
        for label, samples in zip(METRICS, totals[n], strict=True):
            cells = ["—" if us is None else f"{us/1000:.4f}" for us in quantiles(samples)]
            lines.append(f"| {n} | {counts[n]} | {label} | {len(samples)} | " + " | ".join(cells) + " |")
    lines += ["", "Исключён первый захват каждого запуска. Дубли одного процесса связаны. "
              "Выход измерен один раз за запуск, config учитывается при наличии события.",
              "Медиана от 2 наблюдений, p95 от 20, p99 от 100 по ближайшему рангу вверх.",
              "Клавиша отправляется после публикации .pending. Задержка до видимого ответа "
              "включает X11 и планирование потоков. Длительность блокировки GTK отдельно не измеряется."]
    return "\n".join(lines)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("folder", type=Path)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--studio", type=Path, help="Каталог установки DAW Lab")
    mode.add_argument("--report", action="store_true", help="Только чтение архива и отчёт Markdown")
    parser.add_argument("--launches", type=int, help="Запусков на размер, от 1 до 1000, обычно 10")
    parser.add_argument("--repeats", type=int, help="Дублей после прогрева, от 1 до 10, обычно 10")
    parser.add_argument("--regions", type=int, nargs="+", choices=REGIONS)
    parser.add_argument("--limit", type=int, help="Не более указанного числа новых запусков за вызов")
    args = parser.parse_args()
    if args.report and any(v is not None for v in (args.limit, args.launches, args.repeats, args.regions)):
        parser.error("--report читает параметры из plan.json")
    if args.limit is not None and args.limit < 1:
        parser.error("--limit должен быть положительным")
    root = args.folder.resolve()
    try:
        if args.studio:
            studio = args.studio.resolve()
            settings = plan(args.regions or REGIONS, 10 if args.launches is None else args.launches,
                            10 if args.repeats is None else args.repeats, fingerprint(studio))
            collect(root, studio, settings, args.limit)
        print(summary(root))
    except (OSError, ValueError, TypeError, csv.Error, subprocess.CalledProcessError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
