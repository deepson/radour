#!/usr/bin/python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Read-only gap analysis for a Lab Gain runner. Never produces admission evidence."""
import argparse
from copy import deepcopy
import hashlib
import importlib.util
import json
from pathlib import Path
import sys


def sibling(file):
    path = Path(__file__).resolve().parent / file
    if not path.is_file():
        raise ValueError(f"Нет модуля поставки {path.name}")
    spec = importlib.util.spec_from_file_location(path.stem, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def check_archive(series, fresh, path):
    """Compare measurements, not editorial prose. Do not silently upgrade old evidence."""
    payload = series.read(path)
    saved = json.loads(payload, object_pairs_hook=series.unique)
    expected = deepcopy(fresh)
    legacy = "pss_controls" not in saved
    if legacy:
        # The original series-02 writer predates scheduler snapshots and PSS controls.
        series.check(expected["inputs"][0]["observation"] == {"pss": True, "thread_snapshot": False},
                     "Старый формат не подтверждает выбранные условия наблюдения")
        del expected["pss_controls"]
        del expected["inputs"][0]["observation"]
        group = expected["groups"][0]
        del group["observation"], group["timing_sample_sufficient"]
        group["limitations"].pop("no_snapshot")
    for document in (saved, expected):
        notes = document.pop("limitations")
        series.check(type(notes) is list and all(type(x) is str for x in notes), "Неверные пояснения")

    def canonical(data):
        return json.dumps(data, sort_keys=True, allow_nan=False, separators=(",", ":"))

    series.check(canonical(saved) == canonical(expected), "series.json расходится с журналами или report.json")
    return dict(sha256=hashlib.sha256(payload).hexdigest(), legacy=legacy, measurements_match=True)


def read_run(series, folder, row):
    # row comes from the current verifier, never from a saved report's filename.
    compressed = row["file"].endswith(".gz")
    name = f'{row["pair"]:02d}-{row["order"]}-{row["confirmed_mode"]}.json'
    raw = series.read(folder / (name + (".gz" if compressed else "")))
    series.check(hashlib.sha256(raw).hexdigest() == row["raw_sha256"], "Изменился исходный JSON")
    return series.decode(series.unpack(raw, compressed))


def partial_run(row, raw):
    """Only fields whose semantics match the DAW trial. Deliberately incomplete."""
    result = {k: raw[k] for k in ("cycles", "dropped", "xruns", "finish_ns", "pcm_sha256",
                                   "state_sha256", "restored_sha256")}
    result.update(pair=row["pair"], order=row["order"],
                  side={"isolated": "A", "shared": "B"}[row["confirmed_mode"]],
                  conditions={k: raw[k] for k in ("sample_rate", "block_size", "instances")})
    return result


def compare_pair(series, rt, folder, rows, gap):
    left, right = sorted(rows, key=lambda row: row["confirmed_mode"])
    a, b = read_run(series, folder, left), read_run(series, folder, right)
    series.check((left["confirmed_mode"], right["confirmed_mode"]) == ("isolated", "shared")
                 and left["pair"] == right["pair"], "Неполная пара режимов")
    pair = left["pair"]
    rate, block = a["sample_rate"], a["block_size"]
    # Same shared baseline fence as rt_compare.compare_pair. Its full trial
    # requires xruns and GUI checks that this runner did not collect.
    q3 = rt.quantile(a, 750)
    fence = q3 + max(3 * (q3 - rt.quantile(a, 250)), block * 10**7 // rate)

    def metrics(row, raw):
        trial = partial_run(row, raw)
        timing = {k + "_ns": rt.quantile(trial, p) for k, p in series.QUANTILES.items()}
        series.check(all(timing[k + "_ns"] == v for k, v in row["finish_ns"].items()),
                     "Расхождение квантилей полного цикла")
        return dict(**timing, outliers=sum(n for t, n in raw["finish_ns"] if t > fence),
                    deadline_misses=row["deadline_misses"], dropped=raw["dropped"],
                    xruns=raw["xruns"], gui=raw["gui"], caller_cpu_ns=row["caller_cpu_ns"],
                    processing_p999_ns=(raw.get("processing") or {}).get("p999"),
                    wake_p999_ns=raw.get("wake", {}).get("p999"), hosts_max=row["hosts_max"],
                    host_pss_samples=row["pss_samples"], hosts_pss_peak_kib=row["hosts_pss_peak_kib"],
                    full_host_coverage=series.complete_pss(row), raw_sha256=row["raw_sha256"],
                    log_sha256=row["log_sha256"])

    A, B = metrics(left, a), metrics(right, b)
    delta = {}
    for key in ("p50_ns", "p95_ns", "p99_ns", "p999_ns", "max_ns", "outliers", "deadline_misses"):
        delta[key] = B[key] - A[key]
        if delta[key] > 0:
            gate = "host_evidence" if key == "p99_ns" else "rt_compare"
            gap(gate, "worse_" + key, "finish_ns." + key, dict(A=A[key], B=B[key], B_minus_A=delta[key]),
                "Устранить рост у B и повторить всю серию. Учитывать пробуждение и все блоки.", pair)
    if B["p999_ns"] * 10 * rate > 9 * block * 10**9:
        gap("rt_compare", "low_headroom", "finish_ns.p999_ns", B["p999_ns"],
            "Проверить p99.9 B на полном графе, предел 90% периода.", pair)
    if A["deadline_misses"] or B["deadline_misses"]:
        gap("rt_compare", "deadline", "deadline_misses", [A["deadline_misses"], B["deadline_misses"]],
            "Снять заново оба варианта без пропусков планового срока.", pair)
    if A["host_pss_samples"] != B["host_pss_samples"]:
        gap("rt_compare", "unequal_samples", "resource_samples",
            dict(A_host_samples=A["host_pss_samples"], B_host_samples=B["host_pss_samples"]),
            "Синхронизировать расписание полных срезов. Число срезов должно совпасть без обрезки.", pair)
    for key in ("processing_p999_ns", "wake_p999_ns"):
        if A[key] is not None and B[key] is not None:
            delta[key] = B[key] - A[key]
    if A["full_host_coverage"] and B["full_host_coverage"]:
        delta["hosts_pss_peak_kib"] = B["hosts_pss_peak_kib"] - A["hosts_pss_peak_kib"]
        if B["hosts_pss_peak_kib"] * 100 > A["hosts_pss_peak_kib"] * 90 or B["hosts_max"] >= A["hosts_max"]:
            gap("host_evidence", "host_saving", "hosts_pss_peak_kib", delta["hosts_pss_peak_kib"],
                "Проверить экономию PSS от 10% и уменьшение числа процессов в каждой паре.", pair)
    else:
        gap("rt_compare", "incomplete_pss", "hosts_pss_peak_kib", None,
            "Подтвердить все процессы и доступность PSS на каждом срезе.", pair)
    return dict(pair=pair, order="AB" if left["order"] == 1 else "BA", A=A, B=B,
                outlier_fence_ns=fence, delta=delta)


def missing_contracts(gap, rt):
    # The validated runner schema enforces gui=false and xruns=null, and
    # checks only the Lab Gain fixture's state. No conversion into positive evidence.
    gap("rt_compare", "xruns_unknown", "xruns", None,
        "Снять счётчик xruns бэкенда в том же окне с каждой стороны. Программные сроки его не заменяют.")
    gap("rt_compare", "no_gui_series", "conditions.gui", False,
        "Запланировать минимум пять пар open и пять closed. Прогон без редактора не подтверждает closed.")
    for key in rt.GUI:
        gap("rt_compare", "gui_" + key, "gui_checks." + key, None,
            {"open": "Открыть редактор каждого плагина.",
             "paint": "Проверить содержимое и перерисовку.",
             "edit": "Изменить параметр в GUI и проверить реакцию DSP.",
             "close": "Закрыть окно без ошибки.",
             "reopen": "Открыть редактор повторно и проверить сохранённое значение."}[key])
    gap("rt_compare", "scope", "pss_peak_kib/processes_peak/resource_samples", "yabridge hosts",
        "Зафиксировать границы всей тестовой группы, включая сервер. Суммировать PSS в одном срезе, "
        "снять пики процессов и PSS, минимум один полный срез на 10 с, одинаковое число во всех прогонах.")
    gap("rt_compare", "session", "pcm_sha256/state_sha256/restored_sha256", "Lab Gain",
        "Сверить PCM полного графа с PDC и без bypass, состояние и маршруты после повторного открытия "
        "проекта DAW. Один эталон, длина и число циклов для обеих серий.")
    gap("group_stage", "source", "source_pin/inventory", None,
        "Проверить исходный изолированный профиль по доверенной SHA-256 profile.json. "
        "Взять inventory из group_stage, сверить DLL, обёртку, сборку, префикс, разрядность и ссылки.")
    gap("groups", "chain", "chains.*.members/compatible", None,
        "Указать один путь VST2 четыре раза по порядку. Подтвердить совместимость, отсутствие конфликтов, "
        "пересечения нагрузок и запретов isolated. Не превышать max_instances.")
    gap("host_evidence", "capabilities", "graphs.*.features/checks", None,
        "Подтвердить audio, automation, gui, state, pdc, routing, host_mode и все функции графа в обоих режимах.")
    gap("host_evidence", "manifest", "environment_sha256/graph_sha256/conditions.manifest_sha256", None,
        "До замеров закрепить окружение, граф, сигнал, методику, прогрев и номера всех пар open/closed. "
        "Получить manifest у host_evidence --manifests, записать его при измерении.")
    gap("rt_compare", "profiles", "profiles.A/B.runtime/host_mode", None,
        "Сверить runtime с inventory, менять только размещение A isolated → B shared, проверить реальные хосты.")
    gap("groups", "cpu_missing", "resources[].cpu_us", "caller_cpu_ns",
        "Измерить среднее CPU-время обработки на блок всей выбранной группы в мкс. CPU вызывающего потока недостаточно.")
    gap("groups", "rss_missing", "resources[].rss_kib", "hosts_pss_peak_kib",
        "Измерить отдельно суммарную RSS в КиБ. В каждой паре нужны экономия одного ресурса CPU или RSS "
        "от 5% и отсутствие ухудшения остальных, включая p99.")
    gap("host_evidence", "resource_binding", "resources[].pair/side/run_sha256", None,
        "Связать каждую запись CPU/RSS с полной записью runs по pair, side и host_evidence.digest(run).")
    gap("host_evidence", "trials", "evidence.*.trials/report", None,
        "Сохранить полные прогоны DAW с source=measured и их rt_compare --json. "
        "Нужны отсутствие замечаний, снижение PSS от 10% и числа процессов в каждой паре.")
    gap("group_stage", "approval", "toml/approval", None,
        "Только после допуска host_evidence сверить точный TOML без пустой group, просмотреть новую "
        "ревизию, запросить решение оператора о риске общего отказа и проверить результат.")


def assess(folder, archive=None):
    series = sibling("../wine_probe/series.py")
    rt = sibling("rt_compare.py")
    folder = Path(folder)
    series.check(folder.is_dir() and folder.resolve() == folder.absolute(), "Нужен каталог runner без ссылок")
    data = series.analyze([folder])
    archived = check_archive(series, data, archive) if archive else None
    group, = data["groups"]
    source, = data["inputs"]
    # No field in a runner report can upgrade its status to full DAW evidence.
    series.check(data["auto_grouping_allowed"] is False, "Неожиданная политика runner")
    gaps = []

    def gap(gate, code, field, observed, action, pair=None):
        issue = dict(gate=gate, code=code, field=field, observed=observed, action=action)
        if pair is not None:
            issue["pair"] = pair
        gaps.append(issue)

    cycles = group["cycles"]
    block = group["block_size"]
    minimum = max(rt.MIN_CYCLES, (rt.MIN_SECONDS * data["sample_rate"] + block - 1) // block)
    if cycles < minimum:
        gap("rt_compare", "short_run", "cycles", cycles,
            f"Снять минимум {minimum} циклов на сторону после прогрева, от {rt.MIN_SECONDS} с и {rt.MIN_CYCLES} циклов.")
    if group["pairs"] < rt.MIN_PAIRS:
        gap("rt_compare", "few_pairs", "pairs", group["pairs"],
            f"Минимум {rt.MIN_PAIRS} полных пар на каждое состояние GUI, с разницей AB и BA не более одной.")
    if abs(group["AB"] - group["BA"]) > 1:
        gap("rt_compare", "order_imbalance", "order", [group["AB"], group["BA"]],
            "Чередовать AB и BA внутри каждой серии.")
    pairs = [compare_pair(series, rt, folder, group["runs"][i:i+2], gap)
             for i in range(0, len(group["runs"]), 2)]
    counts = [row["pss_samples"] for row in group["runs"]]
    if len(set(counts)) > 1:
        gap("host_evidence", "unequal_series_samples", "resource_samples", counts,
            "Собрать один и тот же объём полных срезов для всех сторон и состояний GUI.")
    missing_contracts(gap, rt)
    return dict(schema_version=1, decision="blocked", auto_grouping_allowed=False,
                report_sha256=source["report_sha256"], archive=archived, gain_sha256=data["gain_sha256"],
                runtime_sha256=data["runtime_sha256"], build_sha256=source["build_sha256"],
                sample_rate=data["sample_rate"], block_size=block, instances=data["instances"],
                cycles=cycles, minimum_cycles=minimum, seconds_per_run=group["seconds_per_run"],
                headless_pairs=group["pairs"], eligible_pairs={"open": 0, "closed": 0},
                runner_limitations=group["limitations"], pairs=pairs, gaps=gaps,
                scheduler_review="Зафиксировать политику вызывающего потока, ответ yabridge и политики "
                                 "потоков хостов после прогрева. Снимок вызывающего потока не подтверждает RT DSP.")


def human(result):
    print("ОБЪЕДИНЕНИЕ ЗАПРЕЩЕНО. Lab Gain VST2 ×", result["instances"])
    print(f'{result["sample_rate"]} Гц, блок {result["block_size"]}. Пар без GUI — {result["headless_pairs"]}. '
          f'{result["seconds_per_run"]:.3f} с на прогон. Пригодных пар open/closed нет.')
    for pair in result["pairs"]:
        print(f'Пара {pair["pair"]} {pair["order"]}, p99.9 полного цикла B − A '
              f'{pair["delta"]["p999_ns"] / 1000:+.3f} мкс')
        if "hosts_pss_peak_kib" in pair["delta"]:
            print(f'  Хосты A → B {pair["A"]["hosts_max"]} → {pair["B"]["hosts_max"]}, '
                  f'пик PSS хостов B − A {pair["delta"]["hosts_pss_peak_kib"]:+d} КиБ.')
    for item in result["gaps"]:
        where = f', пара {item["pair"]}' if "pair" in item else ""
        print(f'[{item["gate"]}{where}] {item["field"]} = '
              f'{json.dumps(item["observed"], ensure_ascii=False)}. {item["action"]}')
    print(result["scheduler_review"])
    for note in result["runner_limitations"].values():
        print(f"[runner] {note}")


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("runner", type=Path)
    parser.add_argument("--series", type=Path, help="cross-check a saved single-input series.json")
    parser.add_argument("--json", action="store_true")
    args = parser.parse_args(argv)
    try:
        result = assess(args.runner, args.series)
    except (OSError, ValueError, TypeError, KeyError, IndexError, AttributeError, RuntimeError) as exc:
        parser.error(str(exc))
    if args.json:
        print(json.dumps(result, ensure_ascii=False, sort_keys=True, allow_nan=False))
    else:
        human(result)
    return 1


if __name__ == "__main__":
    sys.dont_write_bytecode = True
    sys.exit(main())
