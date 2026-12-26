#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Сверка локальных отчётов Lab Gain. Читает только report.json и парные журналы и JSON."""
import argparse
from collections import Counter, defaultdict
from functools import lru_cache
import gzip
import hashlib
import io
import json
from pathlib import Path
import re
import stat
from statistics import median
import struct
import sys
import zlib

RATE = 48000
MODES = {"isolated": "individually, 64-bit", "shared": 'plugin group "lab-gain-probe", 64-bit'}
POLICIES = {0: "OTHER", 1: "FIFO", 2: "RR", 3: "BATCH", 5: "IDLE", 6: "DEADLINE"}
QUANTILES = {"p50": 500, "p95": 950, "p99": 990, "p999": 999, "max": 1000}
PINNED_RUNTIME = "7b85b48f2b2287658f14b398c4c7db78149653784d9fab4a4401564417d07ae0"
PINNED_GAIN = "5fece8de32d45b6e9d0c58f19abb56220c0b3e3a407dee00f9b0d6973f9e5789"
PACKAGES = ["wine-staging-11.22-1", "yabridge-5.1.1-10", "yabridgectl-5.1.1-10"]
LIMITATIONS = [
    "Проверена одна синтетическая цепочка из четырёх экземпляров Lab Gain VST2 x64 при 48 кГц.",
    "Для оценки объёма данных взяты ориентиры rt_compare.py. Нужны пять пар с чередованием порядка, "
    "10 000 блоков и минимум 300 секунд на прогон.",
    "Нет звуковой карты, аппаратного счётчика xrun, проверки GUI и реальной сессии DAW.",
    "PSS охватывает только процессы хоста yabridge. Опрос влияет на нагрузку и может пропускать пики.",
    "Политика вызывающего потока измерена на границах прогона. Снимок после прогрева не доказывает "
    "сохранение политики или назначение конкретного потока во время обработки.",
    "Из гистограммы пересчитано время завершения. Для обработки доступны только сводные значения.",
    "Сверка локальных файлов проверяет согласованность. Подлинность эксперимента она не устанавливает.",
]


def check(value, why):
    if not value:
        raise ValueError(why)


def number(n, low=0, high=2**63 - 1):
    check(type(n) is int and low <= n <= high, "Неверное целочисленное поле отчёта")
    return n


def unique(pairs):
    result = dict(pairs)
    check(len(result) == len(pairs), "Повтор ключа JSON")
    return result


def decode(text):
    def invalid(_):
        raise ValueError("Ожидались только целые числа JSON")
    return json.loads(text, object_pairs_hook=unique, parse_float=invalid, parse_constant=invalid)


def read(path):
    info = path.lstat()
    check(stat.S_ISREG(info.st_mode) and info.st_size <= 4 * 1024**2,
          "Нужны обычные файлы до 4 МиБ без символьных ссылок")
    return path.read_bytes()


def match(obj, expected):
    for key, value in expected.items():
        check(key in obj and type(obj[key]) is type(value) and obj[key] == value,
              f"Не совпало поле {key}")


@lru_cache(maxsize=32)
def reference(block, cycles):
    # Independent reference: two factors of 1/2 in the four-stage chain.
    packets = []
    for bank in range(17):
        words = [((73 * i + 59 * bank + 31 * (i // block)) % 1023 - 511) / 2048
                 for i in range(2 * block)]
        packets.append(struct.pack(f"<{2 * block}f", *words))
    pcm = hashlib.sha256()
    for i in range(cycles):
        pcm.update(packets[i % 17])
    return {"pcm_sha256": pcm.hexdigest(),
            "state_sha256": hashlib.sha256(struct.pack("<4f", .5, 1, .5, 1)).hexdigest()}


def scheduler(s):
    raw = number(s["raw_policy"], high=2**31 - 1)
    policy = POLICIES.get(raw & ~0x40000000, "unknown")
    priority = number(s["priority"], 0, 99)
    check((priority > 0) == (policy in ("RR", "FIFO")) and s["policy"] == policy,
          "Политика планирования и приоритет несовместимы")
    number(s["nice"], -20, 19)
    number(s["allowed_cpus"], 1)
    check(s.keys() == {"policy", "priority", "raw_policy", "nice", "allowed_cpus"},
          "Неверные поля планирования")
    return s


def ordered_stats(stats, cycles):
    prev_rank, prev_time = 0, -1
    for name, part in QUANTILES.items():
        if name == "p95" and name not in stats:
            continue
        rank = (cycles * part + 999) // 1000
        value = number(stats[name])
        check(prev_time <= value and (prev_rank != rank or prev_time == value),
              "Несогласованные квантили")
        prev_rank, prev_time = rank, value
    return {key: stats[key] for key in QUANTILES if key in stats}


def audio(raw, block, cycles, *, gui=False):
    budget = block * 10**9
    hashes = reference(block, cycles)
    match(raw, {"schema": 1, "backend": "yabridge", "sample_rate": RATE, "instances": 4,
                "block_size": block, "cycles": cycles, "budget_floor_ns": budget // RATE,
                "dropped": 0, "gui": gui, "xruns": None, "restored_sha256": hashes["state_sha256"],
                **hashes})
    last = total = misses = 0
    finish = {}
    for value, count in raw["finish_ns"]:
        last = number(value, last + 1)
        total += number(count, 1, cycles)
        if value * RATE > budget:
            misses += count
        for key, part in QUANTILES.items():
            if total * 1000 >= cycles * part:
                finish.setdefault(key, value)
    check(total == cycles, "Неверная длина гистограммы завершения")
    match(raw, {"deadline_misses": misses})
    match(raw["finish"], finish)
    process = raw.get("processing")
    if process is not None:
        process = ordered_stats(process, cycles)
        check(all(val <= finish[key] for key, val in process.items()), "Обработка дольше завершения")
    if "wake" in raw:
        wake = ordered_stats(raw["wake"], cycles)
        check(all(val <= finish[key] for key, val in wake.items()), "Пробуждение позже завершения")
        if process:
            check(wake["max"] + process["max"] >= finish["max"], "Несогласованные максимумы")
    return {"finish_ns": finish, "processing_ns": process, "deadline_misses": misses, **hashes,
            "restored_sha256": raw["restored_sha256"], "caller_cpu_ns": number(raw["caller_cpu_ns"], 1),
            "scheduler_before": scheduler(raw["scheduler_before"]),
            "scheduler_after": scheduler(raw["scheduler_after"])}


def check_snapshot(data):
    check(data.keys() == {"phase", "unreadable_maps", "loader", "hosts"} and data["phase"] == "after_warmup",
          "Неверная фаза или поля снимка")
    number(data["unreadable_maps"])
    policies = {**POLICIES, 7: "EXT"}
    for role in ("loader", "hosts"):
        sample = data[role]
        check(sample.keys() == {"processes", "missed", "groups"} and type(sample["groups"]) is list,
              "Неожиданные поля наблюдения")
        n = number(sample["processes"])
        missed = number(sample["missed"])
        count = 0
        previous = None
        for g in sample["groups"]:
            check(g.keys() == {"policy", "raw_policy", "priority", "nice", "threads"},
                  "Неожиданные поля группы потоков")
            raw = number(g["raw_policy"], high=2**31 - 1)
            priority = number(g["priority"], 0, 99)
            key = raw, priority, number(g["nice"], -20, 19)
            check(previous is None or previous < key, "Повтор или неверный порядок групп потоков")
            previous = key
            check(g["policy"] == policies.get(raw, "unknown") and (priority > 0) == (raw in (1, 2)),
                  "Политика потока и приоритет несовместимы")
            count += number(g["threads"], 1)
        check(count + missed >= n and (n > 0 or count + missed == 0), "Несогласованное число потоков")
    check(data["loader"]["processes"] == 1, "Ожидался один загрузчик")
    return data


def snapshot_complete(row):
    data = row.get("thread_snapshot")
    expected = 4 if row["confirmed_mode"] == "isolated" else 1
    return bool(data and data["hosts"]["processes"] == expected and not data["unreadable_maps"]
                and all(not data[k]["missed"] for k in ("loader", "hosts")))


def log_checks(text, mode, pss_enabled=True, take_snapshot=False):
    expected = {"hosting mode": MODES[mode], "plugin": "/probe/fixture/Gain.dll",
                "host": "/runtime/yabridge/yabridge-host.exe", "plugin type": "VST2",
                "library": "/runtime/yabridge/libyabridge-vst2.so"}
    records = defaultdict(dict)
    samples = None
    markers = []
    snapshots = []
    disabled = 0
    for line in text.splitlines():
        if line.startswith("LAB_OBSERVER "):
            check(samples is None, "Повтор наблюдения")
            samples = decode(line.split(" ", 1)[1])
        elif line == "LAB_PSS_DISABLED":
            disabled += 1
        elif line.startswith("LAB_SCHEDULER "):
            snapshots.append(check_snapshot(decode(line.split(" ", 1)[1])))
        elif line in ("LAB_WINDOW_BEGIN", "LAB_WINDOW_END", "LAB_SNAPSHOT_READY"):
            markers.append(line)
        parsed = re.fullmatch(r"\d\d:\d\d:\d\d \[(Gain-[^\]]+)\] ([a-z ]+):\s+'([^']*)'", line)
        if parsed:
            ident, key, value = parsed.groups()
            if key in expected or key == "realtime":
                check(key not in records[ident], "Дублирование записи yabridge")
                records[ident][key] = value
    expected_markers = (["LAB_SNAPSHOT_READY"] if take_snapshot else []) + ["LAB_WINDOW_BEGIN", "LAB_WINDOW_END"]
    check(len(records) == 8 and markers == expected_markers,
          "Ожидались восемь загрузок и одно окно наблюдения")
    check(len(snapshots) == int(take_snapshot), "Нет снимка потоков или есть лишний снимок")
    check(disabled == int(not pss_enabled) and (pss_enabled or samples == []), "Режим наблюдения PSS не совпал")
    for record in records.values():
        match(record, expected)
    flags = Counter(r.get("realtime", "unknown") for r in records.values())
    check(flags.keys() <= {"yes", "no", "unknown"}, "Неизвестный флаг realtime")
    check(type(samples) is list, "Нет наблюдений за процессами")
    counts, pss, skipped = [], [], []
    for row in samples:
        counts.append(number(row["hosts"]))
        skipped.append(number(row["inaccessible"]))
        if row["pss_kib"] is not None:
            check(row["hosts"] > 0, "PSS без процесса")
            pss.append(number(row["pss_kib"], 1))
    target = 4 if mode == "isolated" else 1
    extra = {"thread_snapshot": snapshots[0]} if snapshots else {}
    return {**extra, "confirmed_mode": mode, "instance_records": 8, "reported_realtime": dict(flags),
            "samples": len(counts), "hosts_min": min(counts, default=None), "hosts_max": max(counts, default=None),
            "host_count_confirmed": bool(counts) and set(counts) == {target}, "inaccessible_max": max(skipped, default=None),
            "pss_samples": len(pss), "hosts_pss_peak_kib": max(pss, default=None)}


def unpack(payload, compressed):
    if not compressed:
        return payload
    try:
        with gzip.GzipFile(fileobj=io.BytesIO(payload), mode="rb") as stream:
            data = stream.read(16 * 1024**2 + 1)
    except (OSError, EOFError, zlib.error) as error:
        raise ValueError("Повреждённый архив измерения") from error
    check(len(data) <= 16 * 1024**2, "Архив измерения превышает 16 МиБ после распаковки")
    return data


def verify_run(directory, summary, pair, slot, mode, block, cycles, compressed=False,
               pss_enabled=True, take_snapshot=False):
    name = f"{pair:02d}-{slot}-{mode}"
    suffix = ".gz" if compressed else ""
    raw = read(directory / (name + ".json" + suffix))
    log = read(directory / (name + ".log" + suffix))
    record = decode(unpack(raw, compressed))
    timing = audio(record, block, cycles)
    host = log_checks(unpack(log, compressed).decode(errors="replace"), mode, pss_enabled, take_snapshot)
    check(("thread_snapshot" in summary) == take_snapshot, "Снимок в сводке не соответствует настройке")
    if take_snapshot:
        check_snapshot(summary["thread_snapshot"])
    match(summary, {"pair": pair, "order": slot, "p999_ns": timing["finish_ns"]["p999"], **host,
                    **{k: timing[k] for k in ("deadline_misses", "caller_cpu_ns", "pcm_sha256", "state_sha256")}})
    check(all(number(v, 1) for v in summary["reported_realtime"].values()), "Неверный счётчик realtime")
    for key in ("scheduler_before", "scheduler_after"):
        check(scheduler(summary[key]) == timing[key], "Планировщик отличается от исходного JSON")
    return {"pair": pair, "order": slot, "file": name + ".json" + suffix,
            "raw_sha256": hashlib.sha256(raw).hexdigest(),
            "histogram_sha256": hashlib.sha256(json.dumps(record["finish_ns"]).encode()).hexdigest(),
            "log_sha256": hashlib.sha256(log).hexdigest(), **host, **timing}


def report(path):
    if path.is_dir():
        path = path / "report.json"
    payload = read(path)
    obj = decode(payload)
    match(obj, {"schema": 1, "executed": True, "runtime_files": 1808, "runtime_sha256": PINNED_RUNTIME,
                "sample_rate": RATE, "instances": 4, "packages": PACKAGES})
    check(obj["fixture_sha256"]["Gain64.dll"] == PINNED_GAIN, "Неизвестная версия Gain")
    fingerprints = [*obj["fixture_sha256"].values(), *obj["source_sha256"].values(), obj["xvfb_sha256"]]
    check("probe-yabridge" in obj["fixture_sha256"] and {"gain.c", "observer.py", "host.cc", "build.py"}
          <= obj["source_sha256"].keys() and all(re.fullmatch(r"[a-f0-9]{64}", s) for s in fingerprints),
          "Неверные отпечатки сборки")
    block = number(obj["block_size"])
    check(block in (64, 128, 256), "Неверная длина блока")
    compressed = "long_seconds" in obj
    if compressed:
        seconds = number(obj["long_seconds"], 300, 600)
        cycles = (seconds * RATE + block - 1) // block
        match(obj, {"cycles": cycles, "sidecar_compression": "gzip", "timeout_seconds": 150 + seconds})
    else:
        check("sidecar_compression" not in obj and "timeout_seconds" not in obj,
              "Неполные параметры длительного режима")
        cycles = number(obj["cycles"], 128, 10000)
    if "native_control" in obj:
        control = obj["native_control"]
        match(control, {"case": [RATE, block, 4, 128], "pcm_sha256": reference(block, 128)["pcm_sha256"]})
        scheduler(control["policy"])
    series, runs = obj["series"], obj["runs"]
    settings = obj.get("observation", {"pss": True, "thread_snapshot": False})
    check(settings.keys() == {"pss", "thread_snapshot"} and all(type(v) is bool for v in settings.values()),
          "Неверные условия наблюдения")
    check(len(runs) == len(series) and len(runs) in range(2, 11, 2), "Неполные пары")
    first = series[0][2]
    check(first in MODES, "Неизвестный режим")
    modes = sorted(MODES, key=lambda mode: mode != first)
    rows = []
    for i, summary in enumerate(runs):
        pair, slot = i // 2 + 1, i % 2 + 1
        mode = modes[(pair + slot) % 2]
        check(series[i] == [pair, slot, mode] and all(type(v) is int for v in series[i][:2]),
              "Нарушена последовательность AB/BA")
        try:
            rows.append(verify_run(path.parent, summary, pair, slot, mode, block, cycles, compressed,
                                   settings["pss"], settings["thread_snapshot"]))
        except (ValueError, KeyError, TypeError) as error:
            raise ValueError(f"Пара {pair}, ход {slot}, {mode}. {error}") from error
    signature = {key: obj[key] for key in ("source_sha256", "fixture_sha256", "xvfb_sha256")}
    return {"report_sha256": hashlib.sha256(payload).hexdigest(), "block_size": block, "cycles": cycles,
            "build_sha256": hashlib.sha256(json.dumps(signature, sort_keys=True).encode()).hexdigest(),
            "long_seconds": obj.get("long_seconds"), "sidecar_compression": obj.get("sidecar_compression"),
            "native_control_pcm_verified": "native_control" in obj, "observation": settings, "runs": rows}


def complete_pss(row):
    return (row["host_count_confirmed"] and row["inaccessible_max"] == 0
            and row["pss_samples"] == row["samples"])


def group(block, cycles, runs, pss_enabled=True, take_snapshot=False):
    pair_count = len(runs) // 2
    ab = sum(r["confirmed_mode"] == "isolated" for r in runs[::2])
    ba = pair_count - ab
    frames = block * cycles
    policies = [r[k] for r in runs for k in ("scheduler_before", "scheduler_after")]
    same_policy = all(p == policies[0] for p in policies)
    issues = {}
    if pair_count < 5:
        issues["few_pairs"] = "Меньше пяти пар при одинаковых условиях."
    if min(ab, ba) == 0 or abs(ab - ba) > 1:
        issues["order"] = "Порядок AB и BA не сбалансирован."
    if cycles < 1000:
        issues["tail"] = "При таком числе блоков p99,9 совпадает с максимумом по определению."
    if cycles < 10000:
        issues["few_cycles"] = "Менее 10 000 блоков на прогон."
    if frames < 300 * RATE:
        issues["duration"] = "Прогон короче 300 секунд. Для длительного режима предусмотрен --long-seconds."
    if not same_policy:
        issues["scheduler"] = "Поменялись параметры планирования вызывающего потока."
    if any(p["policy"] not in ("FIFO", "RR", "DEADLINE") for p in policies):
        issues["caller_rt"] = "У вызывающего потока не подтверждён режим реального времени на всех границах."
    if any(r["reported_realtime"] != {"yes": 8} for r in runs):
        issues["bridge_rt"] = "yabridge не подтвердил realtime для каждой загрузки."
    if take_snapshot and not all(snapshot_complete(r) for r in runs):
        issues["snapshot"] = "В снимке после прогрева пропущены процессы или потоки, либо число хостов отличается."
    if not take_snapshot:
        issues["no_snapshot"] = "Политики потоков хостов после прогрева не запрашивались."
    if not pss_enabled:
        issues["pss_disabled"] = "Периодический опрос отключён для контроля. PSS и число хостов в ходе обработки не измерялись."
    if pss_enabled and not all(r["host_count_confirmed"] for r in runs):
        issues["hosts"] = "Наблюдатель не подтвердил ожидаемое число процессов на всех отсчётах."
    if pss_enabled and not all(complete_pss(r) for r in runs):
        issues["pss"] = "PSS или список процессов неполны. Сравнение памяти исключено."
    if pss_enabled and any(r["pss_samples"] * RATE < 10 * frames for r in runs):
        issues["sparse_pss"] = "Имеется менее десяти отсчётов PSS в секунду хотя бы в одном прогоне."
    if any(r["deadline_misses"] for r in runs):
        issues["deadline"] = "Есть превышения срока обработки блока."
    if not all(r["processing_ns"] for r in runs):
        issues["processing"] = "Не во всех исходных файлах есть статистика времени обработки."
    # Median of pairwise B-A differences, never a percentile of pooled quantiles.
    pairs = [sorted(runs[i:i+2], key=lambda r: r["confirmed_mode"]) for i in range(0, len(runs), 2)]

    def delta(metric):
        return median(metric(b) - metric(a) for a, b in pairs)

    differences = {"finish_p999_ns": delta(lambda r: r["finish_ns"]["p999"]),
                   "processing_p999_ns": None if "processing" in issues else delta(lambda r: r["processing_ns"]["p999"]),
                   "hosts_pss_peak_kib": (delta(lambda r: r["hosts_pss_peak_kib"])
                                          if pss_enabled and "pss" not in issues else None)}
    timing_limits = {"few_pairs", "order", "few_cycles", "duration"}
    insufficient = timing_limits | {"sparse_pss", "hosts", "pss", "pss_disabled"}
    return {"block_size": block, "cycles": cycles, "pairs": pair_count, "AB": ab, "BA": ba,
            "seconds_per_run": frames / RATE, "budget_floor_ns": block * 10**9 // RATE,
            "blocks_above_p999_rank": cycles // 1000,
            "observation": {"pss": pss_enabled, "thread_snapshot": take_snapshot},
            "timing_sample_sufficient": timing_limits.isdisjoint(issues),
            "scheduler_constant": same_policy, "sample_sufficient": insufficient.isdisjoint(issues),
            "limitations": issues,
            "median_paired_delta_shared_minus_isolated": differences, "runs": runs}


def pss_controls(groups):
    """Compare median timing by host mode only for matched sampling conditions."""
    by_condition = defaultdict(dict)
    for g in groups:
        key = (g["block_size"], g["cycles"], g["build_sha256"], g["observation"]["thread_snapshot"])
        by_condition[key][g["observation"]["pss"]] = g
    results = []
    for (block, cycles, build, snapshot), sides in by_condition.items():
        if len(sides) != 2:
            continue
        off, on = sides[False], sides[True]
        reason = None
        if (off["AB"], off["BA"]) != (on["AB"], on["BA"]):
            reason = "Разный баланс порядка или число пар."
        elif not all(g["scheduler_constant"] for g in (off, on)) or (
                off["runs"][0]["scheduler_before"] != on["runs"][0]["scheduler_before"]):
            reason = "Разные параметры планирования вызывающего потока."
        elif {"pss", "sparse_pss", "hosts"} & on["limitations"].keys():
            reason = "Недостаточно регулярных наблюдений в серии с опросом."
        elif any("snapshot" in g["limitations"] for g in (on, off)):
            reason = "Неполные снимки потоков."
        for mode in MODES:
            def difference(metric):
                samples = [[r[metric]["p999"] for r in g["runs"] if r["confirmed_mode"] == mode]
                           for g in (off, on)]
                return median(samples[1]) - median(samples[0])

            results.append({"block_size": block, "cycles": cycles, "build_sha256": build,
                            "thread_snapshot": snapshot, "mode": mode, "excluded": reason,
                            "finish_p999_on_minus_off_ns": difference("finish_ns") if not reason else None,
                            "processing_p999_on_minus_off_ns": (difference("processing_ns")
                                if not reason and all("processing" not in g["limitations"] for g in (on, off))
                                else None)})
    return results


def analyze(paths):
    check(paths, "Нужен хотя бы один результат runner")
    inputs, groups = [], defaultdict(list)
    seen = set()
    for i, path in enumerate(paths, 1):
        info = report(path)
        rows = info.pop("runs")
        for r in rows:
            key = r["histogram_sha256"], r["caller_cpu_ns"]
            check(key not in seen, "Повтор измерения с тем же временем CPU и гистограммой")
            seen.add(key)
            r["report"] = i
        settings = info["observation"]
        groups[info["block_size"], info["cycles"], info["build_sha256"],
               settings["pss"], settings["thread_snapshot"]].extend(rows)
        inputs.append(info)
    limits = list(LIMITATIONS)
    if any(not entry["native_control_pcm_verified"] for entry in inputs):
        limits.append("В раннем формате нет отпечатка нативного контроля.")
    if len({key[2] for key in groups}) > 1:
        limits.append("Разные отпечатки сборок показаны отдельно.")
    summaries = []
    for (block, cycles, build, pss, snapshot), rows in sorted(groups.items()):
        summaries.append({"build_sha256": build, **group(block, cycles, rows, pss, snapshot)})
    return {"schema": "lab-gain-series-v1", "auto_grouping_allowed": False,
            "sample_sufficient": all(g["sample_sufficient"] for g in summaries),
            "sample_rate": RATE, "instances": 4, "packages": PACKAGES, "runtime_sha256": PINNED_RUNTIME,
            "gain_sha256": PINNED_GAIN, "reported_audio_matches_reference": True, "inputs": inputs,
            "groups": summaries, "pss_controls": pss_controls(summaries), "limitations": limits}


def fmt(value):
    return "—" if value is None else str(value).replace(".", ",")


def schedule(s):
    return f"{s['policy']} / {s['priority']} / {s['nice']} / {s['allowed_cpus']}"


def thread_table(runs):
    lines = ["", "### Снимок после прогрева", "",
             "| Отчёт / пара / запуск | Режим | Роль | Процессов | Политика | Приоритет | nice | Потоков | Пропуски |",
             "|---|---|---|---:|---|---:|---:|---:|---:|"]
    for r in runs:
        side = "A" if r["confirmed_mode"] == "isolated" else "B"
        for key, name in (("loader", "Загрузчик"), ("hosts", "Хосты")):
            item = r["thread_snapshot"][key]
            for g in item["groups"] or [{}]:
                lines.append(f"| {r['report']} / {r['pair']} / {r['order']} | {side} | {name} | "
                             f"{item['processes']} | {fmt(g.get('policy'))} | {fmt(g.get('priority'))} | "
                             f"{fmt(g.get('nice'))} | {fmt(g.get('threads'))} | {item['missed']} |")
    return lines + ["", "Пропуски указаны для всей роли. Число процессов относится к моменту снимка.", ""]


def markdown(data):
    sufficiency = ("Формальные пороги объёма выборки достигнуты. Ограничения стенда сохраняются."
                   if data["sample_sufficient"] else "Выборка не достигла всех порогов объёма измерений.")
    lines = ["# Сравнение режимов yabridge на Lab Gain", "",
             "**Автоматическая группировка запрещена.** " + sufficiency,
             "", "Сверены контрольные суммы стереосигнала и восстановленных параметров. "
             "A означает отдельные хосты, B — общую группу lab-gain-probe. Гистограмма завершения включает "
             "задержку пробуждения. Все времена в таблице указаны в наносекундах.",
             "", "Пакеты " + ", ".join(data["packages"]) + ".", ""]
    for g in data["groups"]:
        block, cycles = g["block_size"], g["cycles"]
        delta = g["median_paired_delta_shared_minus_isolated"]
        pss_enabled = g["observation"]["pss"]
        snapshot = g["observation"]["thread_snapshot"]
        profile = ("PSS включён" if pss_enabled else "без PSS") + (" · снимок потоков" if snapshot else "")
        lines += [f"## Блок {block} · {cycles} циклов · сборка {g['build_sha256'][:12]} · {profile}", "",
                  f"Длительность прогона {fmt(round(g['seconds_per_run'], 3))} с. "
                  f"Бюджет блока {g['budget_floor_ns']} нс с округлением вниз. "
                  f"Число пар AB — {g['AB']}, BA — {g['BA']}. "
                  f"Число блоков после ранга p99,9 — {g['blocks_above_p999_rank']}.", "",
                  "| Отчёт / пара / запуск | Режим | Измерение | p50 | p99 | p99,9 | Максимум | Просрочено |",
                  "|---|---|---|---:|---:|---:|---:|---:|"]
        resources = ["", "| Отчёт / пара / запуск | Режим | Хосты | Подтверждено | Пик PSS, КиБ | PSS / опросы | "
                     "Планировщик / приоритет / nice / CPU | realtime, да |",
                     "|---|---|---|---|---:|---:|---|---:|"]
        for r in g["runs"]:
            side = "A" if r["confirmed_mode"] == "isolated" else "B"
            label = f"| {r['report']} / {r['pair']} / {r['order']} | {side} |"
            for metric, name in (("processing_ns", "Обработка"), ("finish_ns", "Завершение")):
                stats = r[metric] or {}
                values = " | ".join(fmt(stats.get(k)) for k in ("p50", "p99", "p999", "max"))
                late = fmt(r["deadline_misses"]) if metric == "finish_ns" else "—"
                lines.append(f"{label} {name} | {values} | {late} |")
            sch = schedule(r["scheduler_before"])
            if r["scheduler_before"] != r["scheduler_after"]:
                sch += " → " + schedule(r["scheduler_after"])
            count = fmt(r["hosts_min"])
            if r["hosts_max"] != r["hosts_min"]:
                count += "–" + fmt(r["hosts_max"])
            confirmed = ("да" if r["host_count_confirmed"] else "нет") if pss_enabled else "—"
            pss = fmt(r["hosts_pss_peak_kib"]) if complete_pss(r) else "—"
            rt = r["reported_realtime"].get("yes", 0)
            resources.append(f"{label} {count} | {confirmed} | {pss} | {r['pss_samples']} / {r['samples']} "
                             f"| {sch} | {rt} / 8 |")
        lines += resources + ["", "| Сравнение | p99,9 обработки, нс | p99,9 завершения, нс | Пик PSS, КиБ |",
                              "|---|---:|---:|---:|",
                              f"| Медиана парных разностей B − A | {fmt(delta['processing_p999_ns'])} "
                              f"| {fmt(delta['finish_p999_ns'])} | {fmt(delta['hosts_pss_peak_kib'])} |",
                              "", "Прочерк означает отсутствие сопоставимых данных.", ""]
        if snapshot:
            lines += thread_table(g["runs"])
        lines += ["- " + reason for reason in g["limitations"].values()] + [""]
    if data["pss_controls"]:
        lines += ["## Контроль нагрузки наблюдателя", "",
                  "Разность медиан p99,9 в наносекундах, с опросом минус без опроса. "
                  "Разные запуски могут отличаться фоновой нагрузкой. Причинная связь не установлена.", "",
                  "| Сборка | Блок | Циклы | Снимок | Режим | Обработка | Завершение | Причина исключения |",
                  "|---|---:|---:|---|---|---:|---:|---|"]
        for c in data["pss_controls"]:
            side = "A" if c["mode"] == "isolated" else "B"
            lines.append(f"| {c['build_sha256'][:12]} | {c['block_size']} | {c['cycles']} | "
                         f"{'да' if c['thread_snapshot'] else 'нет'} | {side} | "
                         f"{fmt(c['processing_p999_on_minus_off_ns'])} | {fmt(c['finish_p999_on_minus_off_ns'])} | "
                         f"{fmt(c['excluded'])} |")
        lines.append("")
    lines += ["## Ограничения исследования", ""] + ["- " + reason for reason in data["limitations"]]
    return "\n".join(lines) + "\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("reports", type=Path, nargs="+", help="report.json или его каталог")
    parser.add_argument("--out", type=Path, help="новый каталог для series.json и series.md")
    parser.add_argument("--format", choices=["markdown", "json"], default="markdown", help="вывод в терминал")
    args = parser.parse_args()
    result = analyze(args.reports)
    text = markdown(result)
    payload = json.dumps(result, indent=2, ensure_ascii=False) + "\n"
    if args.out:
        args.out.mkdir(mode=0o700)
        (args.out / "series.md").write_text(text, encoding="utf-8")
        (args.out / "series.json").write_text(payload, encoding="utf-8")
    print(payload if args.format == "json" else text, end="")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, TypeError, IndexError, KeyError, AttributeError, RecursionError) as error:
        sys.exit(f"Ошибка проверки Lab Gain. {error}")
