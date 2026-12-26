#!/usr/bin/python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""План испытаний групп yabridge по JSON со stdin. Только чтение."""
import argparse
from collections import Counter, defaultdict
from copy import deepcopy
import hashlib
import json
from pathlib import Path, PurePosixPath
import re
import sys
import unicodedata

if __package__:
    from . import group_families as families, host_evidence as he
else:
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    import group_families as families
    import host_evidence as he

g = he.groups
GAIN = "5fece8de32d45b6e9d0c58f19abb56220c0b3e3a407dee00f9b0d6973f9e5789"
LIVE = ("e744f3db4e9b93d7ed3e3dc7976f6d9dda5e4cb00fe55547449eb5db25cdbc5e",
        "3330564cfb9b5bd1880ef87c33be188be1ce77b12b588295cfd945b89cb91356",
        "76ecda758953ba08a8fda1e8b1d576af6da28baef681927506762d798203a27f")
BREAKDOWN = ("82dadcf251077a51912481072e0c3dfa686304b3e2c1769234f84a7029887229",
             "e0075231c8cb681ce610803ff920f2ea01b720b5352c8057e81c0f8d283592c4")
FAULT_CHECKS = {"others_continued", "recording_intact", "restored", "no_stall", "isolated_retry"}
RT_CHECKS = {"caller_rt", "bridge_rt", "dsp_role_verified", "pss_controls_matched",
             "dsp_rt", "pss_complete"}
TIMES = {"processing_p999_ns", "processing_max_ns", "wake_p999_ns"}
REASONS = {
    "live": "Запись или прослушивание в наушниках. Бережём дубль от сбоя соседней вставки.",
    "failed": "Сбой модуля. Отключить все его копии до отдельной проверки восстановления.",
    "isolated": "Задан ручной запрет на объединение.",
    "unknown": "Нет проверки совместимости модуля.",
    "alias": "У одной DLL или одного ID несколько имён. Сначала устранить неоднозначность.",
    "tracks": "Одна обёртка на разных дорожках. Правило заденет их все.",
    "clap": "CLAP пока не поддержан подготовкой профиля.",
    "repeat": "Правило охватит все повторы. Их нельзя разделить или пропустить между вставками.",
    "single": "Копии VST3 уже в одном процессе. Дополнительной экономии процессов нет.",
    "conflict": "Общий хост несовместим с соседней вставкой или частотой обновления её окна.",
    "alone": "Нет свободного совместимого соседа в пределах лимита.",
    "gain": "Четыре Gain при 48 кГц и 128 кадрах отклонены по срокам и редким задержкам.",
}


def digest(value):
    g.require(re.fullmatch("[0-9a-f]{64}", g.text(value)), "Нужен SHA-256")
    return value


def normalized(value):
    return unicodedata.normalize("NFC", g.text(value).casefold())


def absolute(value):
    path = PurePosixPath(g.text(value))
    g.require(path.is_absolute() and ".." not in path.parts and str(path) == value
              and not value.startswith("//") and value != "/", "Некорректный абсолютный путь")
    return normalized(value)


def validate(profile, slots):
    g.fields(profile, ("id", "name", "environment_sha256", "source_pin", "host", "runtime", "prefix", "rate", "block",
                       "max_instances", "modules", "tracks"), ("bundle", "safety"))
    g.text(profile["name"])
    absolute(profile["prefix"])
    digest(profile["source_pin"])
    digest(profile["environment_sha256"])
    digest(profile["host"])
    g.require(re.fullmatch("(wine|proton)-[0-9a-f]{64}", g.text(profile["runtime"])), "Нужен ID runtime")
    g.integer(profile["rate"], 1, 768000)
    g.integer(profile["block"], 1, 65536)
    g.integer(profile["max_instances"], 2, g.MAX_INSTANCES)
    modules = profile["modules"]
    g.require(type(modules) is dict and 1 <= len(modules) <= 4096, "Нужна таблица модулей")
    plugins = {}
    for path, mod in modules.items():
        g.fields(mod, ("id", "sha256", "target", "state", "bitness"), ("conflicts", "options"))
        g.text(mod["id"])
        absolute(mod["target"])
        target = PurePosixPath(mod["target"])
        drive = PurePosixPath(profile["prefix"]) / "drive_c"
        suffix = {"vst2": ".dll", "vst3": ".vst3", "clap": ".clap"}[g.plugin_format(path)]
        g.require(drive in target.parents and target.suffix.lower() == suffix
                  and target.relative_to(drive).parts[0].lower() != "windows",
                  "Модуль вне drive_c профиля или несовместимый формат")
        g.integer(mod["bitness"], 64, 64)
        g.require(mod["state"] in ("ready", "unknown", "failed", "isolated"), "Неизвестный статус")
        build = he.digest(dict(target=mod["target"], sha256=digest(mod["sha256"])))
        plugins[path] = dict(runtime=profile["runtime"], prefix=profile["prefix"], build=build,
                             bitness=64, **{k: mod[k] for k in ("options", "conflicts") if k in mod})
    g.validate_plugins(plugins)
    tracks = profile["tracks"]
    g.require(type(tracks) is list and 1 <= len(tracks) <= 4096, "Нужны дорожки")
    known = set()
    slot_count = 0
    for track in tracks:
        g.fields(track, ("id", "name", "usage", "slots", "graph_sha256", "features"))
        g.text(track["name"])
        digest(track["graph_sha256"])
        features = track["features"]
        g.require(type(features) is list and all(g.text(f) in he.EXTRA for f in features)
                  and len(features) == len(set(features)), "Некорректный набор функций графа")
        g.require(g.text(track["id"]) not in known, "Повтор ID дорожки")
        known.add(track["id"])
        g.require(track["usage"] in ("record", "monitor", "playback", "render"), "Неизвестный режим")
        g.require(type(track["slots"]) is list, "Нужен список вставок")
        slot_count += len(track["slots"])
        g.require(slot_count <= 8192, "Слишком много вставок для одного профиля")
        for slot in track["slots"]:
            g.fields(slot, ("id", "module", "name"))
            g.text(slot["name"])
            path = g.text(slot["module"])
            g.require(path in modules and g.text(slot["id"]) not in slots, "Модуль не найден или ID слота занят")
            slots[slot["id"]] = modules[path]
    return dict(version=1, root_id=profile["source_pin"], host=profile["host"], plugins=plugins,
                max_instances=profile["max_instances"], chains={})


def identities(mod):
    return (("id", normalized(mod["id"])), ("sha", mod["sha256"]), ("target", absolute(mod["target"])))


def quarantine(profiles, failed):
    # Transitive closure also catches a changed ID on a renamed copy in another profile.
    links = defaultdict(set)
    stack = list(identities(failed)) if failed else []
    for profile in profiles:
        for mod in profile["modules"].values():
            keys = identities(mod)
            for key in keys:
                links[key].update(keys)
            if mod["state"] == "failed":
                stack.extend(keys)
    bad = set()
    while stack:
        key = stack.pop()
        if key not in bad:
            bad.add(key)
            stack.extend(links[key] - bad)
    return bad


def barriers(profile, bad):
    aliases = Counter(key for mod in profile["modules"].values() for key in identities(mod))
    owners = defaultdict(set)
    for track in profile["tracks"]:
        for slot in track["slots"]:
            owners[slot["module"]].add(track["name"] + " [" + track["id"] + "]")
    reasons = defaultdict(list)
    for path, mod in profile["modules"].items():
        keys = identities(mod)
        if bad.intersection(keys):
            reasons[path].append("failed")
        if mod["state"] in ("isolated", "unknown"):
            reasons[path].append(mod["state"])
        if any(aliases[key] > 1 for key in keys):
            reasons[path].append("alias")
        if len(owners[path]) > 1:
            reasons[path].append("tracks")
        if g.plugin_format(path) == "clap":
            reasons[path].append("clap")
    return reasons, owners


def partition(track, profile, reasons):
    """Maximise potential worker savings, then minimise pairs exposed to the same failure."""
    paths = [s["module"] for s in track["slots"]]
    modules = profile["modules"]
    count = Counter(paths)
    n = len(paths)
    best = [(0, 0)] * (n + 1)
    choice = [1] * n
    notes = []
    for path in paths:
        why = reasons[path].copy()
        if track["usage"] in ("record", "monitor"):
            why.append("live")
        notes.append(why)
    blocked = list(map(bool, notes))
    for i in reversed(range(n)):
        best[i] = best[i + 1]
        if blocked[i]:
            continue
        rejects = set()
        for end in range(i + 2, min(n, i + profile["max_instances"]) + 1):
            if blocked[end - 1]:
                break
            members = Counter(paths[i:end])
            if any(num != count[p] for p, num in members.items()):
                rejects.add("repeat")
                continue
            specs = [modules[p] for p in members]
            if (any(set(members).intersection(m.get("conflicts", [])) for m in specs)
                    or len({m.get("options", {}).get("frame_rate", 60) for m in specs}) > 1):
                rejects.add("conflict")
                break
            workers = sum(num if g.plugin_format(p) == "vst2" else 1 for p, num in members.items())
            if workers == 1:
                rejects.add("single")
                continue
            size = end - i
            score = (workers - 1 + best[end][0], best[end][1] - size * (size - 1))
            if score >= best[i]:
                best[i], choice[i] = score, size
        if choice[i] == 1:
            if count[paths[i]] > 1:
                rejects.add("single" if g.plugin_format(paths[i]) == "vst3" else "repeat")
            notes[i] = sorted(rejects) or ["alone"]
    i = 0
    while i < n:
        end = i + choice[i]
        yield i, end, notes[i], best[i][0] - best[end][0]
        i = end


def check_rt(profile, evidence, proof):
    runs = evidence["trials"]["runs"]
    g.fields(proof, {he.digest(r) for r in runs})
    pairs = defaultdict(dict)
    for run in runs:
        record = proof[he.digest(run)]
        g.fields(record, RT_CHECKS | TIMES)
        for key in sorted(RT_CHECKS):
            g.require(record[key] is True, f'Пара {run["pair"]}, {run["side"]} / {key}')
        for key in sorted(TIMES):
            g.integer(record[key], 0 if key == "wake_p999_ns" else 1, 2**63 - 1)
        p999 = he.rt_compare.quantile(run, 999)
        g.require(record["processing_p999_ns"] <= record["processing_max_ns"] <= run["finish_ns"][-1][0]
                  and max(record["processing_p999_ns"], record["wake_p999_ns"]) <= p999,
                  "Время обработки или пробуждения не согласуется с полным циклом")
        g.require(p999 * 10 * profile["rate"] <= 9 * profile["block"] * 10**9,
                  "Меньше 10% запаса по p99,9")
        pairs[run["pair"]][run["side"]] = record
    for pair, sides in pairs.items():
        for key in sorted(TIMES):
            g.require(sides["B"][key] <= sides["A"][key], f"В паре {pair} выросло {key}")


def explain_rejection(error):
    reason = str(error)
    for token, message in (
        ("xruns", "Зарегистрирован срыв звука."),
        ("deadline_misses", "Не все блоки уложились в срок."),
        ("low_headroom", "Для редких задержек осталось меньше 10% периода."),
        ("worse_p99", "Выросли редкие задержки."),
        ("pcm_mismatch", "Изменились отсчёты звука."),
        ("restore_failed", "После перезагрузки изменилось состояние."),
        ("no consistent PSS", "Экономия памяти и процессов подтверждена не в каждой паре."),
        ("regression-or-xrun", "Выросла нагрузка, задержка или были срывы."),
        ("no-consistent-saving", "Нет устойчивого выигрыша по CPU либо памяти."),
        ("short_run", "Слишком короткий прогон."),
        ("simulation only", "Нужны реальные измерения этого проекта."),
        ("missing adjacent", "В этой поставке нет проверяющего модуля rt_compare.py."),
    ):
        if token in reason:
            return f"{message} ({reason})"
    return f"Серия не подтверждает безопасную экономию без ухудшения звука и задержек ({reason})."


def summary(evidence):
    runs = evidence["trials"]["runs"]
    return {side: dict(worst_p999_ns=max(he.rt_compare.quantile(r, 999) for r in runs if r["side"] == side),
                       peak_pss_kib=max(r["pss_peak_kib"] for r in runs if r["side"] == side))
            for side in ("A", "B")}


def admission(profile, inventory, candidates):
    if "bundle" not in profile:
        return "measure_only", "Нет парных замеров. Нужны по 5 пар от 300 с с открытым и закрытым окном."
    try:
        bundle = profile["bundle"]
        g.fields(bundle, ("project", "evidence"))
        project = bundle["project"]
        expected = deepcopy(inventory)
        for chain in expected["chains"].values():
            chain["compatible"] = True
        g.require(he.canonical(project["inventory"]) == he.canonical(expected)
                  and project["environment_sha256"] == profile["environment_sha256"],
                  "Изменились профиль, окружение, порядок вставок или разбиение")
        g.fields(project["graphs"], candidates)
        for name, row in candidates.items():
            graph = project["graphs"][name]
            g.require(graph["graph_sha256"] == row["graph_sha256"], "Другой граф обработки")
            g.require(sorted(graph["features"]) == sorted(row["features"]), "Не совпали функции графа")
            if row["usage"] == "render":
                g.require("offline" in graph["features"], "Не проверен экспорт")
        he.evaluate(bundle)
    except (ValueError, KeyError, TypeError, AttributeError) as exc:
        return "blocked", explain_rejection(exc)
    try:
        proof = profile.get("safety", {})
        g.fields(proof, ("bundle_sha256", "rt", "faults"))
        g.require(proof["bundle_sha256"] == he.digest(bundle), "Другие измерения")
        g.fields(proof["rt"], candidates)
        g.fields(proof["faults"], {s["id"] for row in candidates.values() for s in row["slots"]})
        for name in candidates:
            check_rt(profile, bundle["evidence"][name], proof["rt"][name])
        for key, values in proof["faults"].items():
            g.fields(values, FAULT_CHECKS)
            for name, passed in values.items():
                g.require(passed is True, f"{key} / {name}")
    except (ValueError, TypeError) as exc:
        return "blocked", f"Не подтверждены режим аудиопотоков, запас по обработке или восстановление ({exc})."
    for name, row in candidates.items():
        row["summary"] = summary(bundle["evidence"][name])
    return "review", ("Проверены сроки, звук и восстановление по представленным данным. В каждой паре "
                      "меньше процессов и минимум на 10% ниже расход памяти по PSS. Решение принимает звукорежиссёр.")


def propose(profile, inventory, bad):
    reasons, owners = barriers(profile, bad)
    incident = any("failed" in r for r in reasons.values())
    rows, candidates = [], {}
    scenario = he.digest({k: v for k, v in profile.items() if k not in ("bundle", "safety")})
    for track in profile["tracks"]:
        for start, end, why, saving in partition(track, profile, reasons):
            slots = track["slots"][start:end]
            paths = [s["module"] for s in slots]
            row = dict(track=track["name"], track_id=track["id"], usage=track["usage"],
                       features=track["features"], graph_sha256=track["graph_sha256"], slots=slots,
                       modules={p: profile["modules"][p]["id"] for p in paths},
                       tracks=sorted(set().union(*(owners[p] for p in paths))),
                       potential_workers_saved=saving, reasons=why, decision="separate")
            rows.append(row)
            if (saving and profile["rate"] == 48000 and profile["block"] == 128
                    and sum(profile["modules"][p]["sha256"] == GAIN for p in paths) >= 4):
                row.update(decision="blocked", reasons=["gain"])
                continue
            if why:
                continue
            name = he.digest([scenario, track["id"], start, end])
            row["chain"] = name
            candidates[name] = row
            inventory["chains"][name] = dict(members=paths, rate=profile["rate"], block=profile["block"],
                                               compatible=False)
    decision, detail = "separate", "Подходящих участков нет."
    if any(row["decision"] == "blocked" for row in rows):
        decision, detail = "blocked", "Группу с четырьмя Gain оставляем выключенной."
    if candidates:
        if incident:
            decision, detail = "measure_only", "После сбоя заново проверить оставшиеся участки в новом графе."
        else:
            decision, detail = admission(profile, inventory, candidates)
        for row in candidates.values():
            row["decision"] = decision
    return dict(id=profile["id"], name=profile["name"], scenario_sha256=scenario,
                decision=decision, explanation=detail, segments=rows, measurement_inventory=inventory)


def strategy(data, failed=None):
    g.fields(data, ("schema_version", "profiles"))
    g.integer(data["schema_version"], 1, 1)
    profiles = data["profiles"]
    g.require(type(profiles) is list and 1 <= len(profiles) <= 64, "Нужно 1..64 профилей")
    slots, inventories = {}, []
    ids, pins, prefixes = set(), set(), set()
    for profile in profiles:
        inventories.append(validate(profile, slots))
        prefix = absolute(profile["prefix"])
        g.require(not any(prefix.startswith(other + "/") or other.startswith(prefix + "/") for other in prefixes),
                  "Вложенные префиксы профилей")
        g.require(g.text(profile["id"]) not in ids and profile["source_pin"] not in pins
                  and prefix not in prefixes, "Профили должны иметь разные ID, ревизии и префиксы")
        ids.add(profile["id"])
        pins.add(profile["source_pin"])
        prefixes.add(prefix)
    g.require(failed is None or failed in slots, "Неизвестный слот отказа")
    impact = []
    if failed is not None:
        before = strategy(data)
        for profile in before["profiles"]:
            for row in profile["segments"]:
                if any(s["id"] == failed for s in row["slots"]) and "chain" in row:
                    impact = [s["id"] for s in row["slots"]]
    bad = quarantine(profiles, slots.get(failed))
    results = [propose(profile, inv, bad) for profile, inv in zip(profiles, inventories)]
    return dict(schema_version=1, auto_grouping_allowed=False, failed_slot=failed,
                interrupted_if_grouped=impact, profiles=results)


def reference(box):
    archive = families.assess([box / f"live-controlled-{i}" for i in (2, 3, 4)],
                              [box / "series-34/series.json"], [box / "scheduler-report/sched-report.json"])
    reader = families.ready.sibling("../wine_probe/breakdown_report.py")
    g.require(tuple(archive["reports"]) == LIVE and archive["gain_sha256"] == GAIN
              and archive["runtime_sha256"] == reader.probe.runner.MANIFEST_SHA
              and archive["decision"] == "blocked", "Не совпала контрольная серия")
    rounds = []
    for index, pin in enumerate(BREAKDOWN, 1):
        path = box / f"breakdown-{index:02d}" / "report.json"
        g.require(hashlib.sha256(reader.read(path)).hexdigest() == pin, "Другой отчёт breakdown")
        rows = reader.analyze(path)
        for pos in range(0, len(rows), 4):
            chunk = rows[pos:pos + 4]
            subset = {r["mode"]: r for r in chunk}
            g.require(subset.keys() == {"native", "direct", "isolated", "shared"}, "Неполный раунд")
            a, b = subset["isolated"], subset["shared"]
            delta = {k: b["chain_ns"][k] - a["chain_ns"][k] for k in ("p50", "p999", "max")}
            rounds.append(dict(report_sha256=pin, order=[r["mode"] for r in chunk], delta_ns=delta,
                               issues=sorted(set(a["issues"] + b["issues"]))))
    return dict(paced=archive, unpaced=rounds)


def explain(report):
    print("Только план. Конфигурация не меняется. Сбой общего хоста прервёт все вставки группы.")
    print("Без групп копии VST3 и CLAP всё равно могут разделять один процесс.")
    print("При равной экономии выбираем меньшие группы, чтобы при сбое потерять меньше обработки.")
    if report["interrupted_if_grouped"]:
        print("При отказе в исходной предложенной группе прервались бы",
              ", ".join(report["interrupted_if_grouped"]))
        print("Сначала заглушить неисправный модуль, проверить остальные по одному и сверить состояние.")
    labels = dict(separate="Оставить отдельно", measure_only="Только замер", blocked="Отклонено",
                  review="На ручное рассмотрение")
    for profile in report["profiles"]:
        print(f'\n{profile["name"]} — {profile["explanation"]}')
        for row in profile["segments"]:
            inserts = " → ".join(f'{s["name"]} [{s["id"]}]' for s in row["slots"])
            print(f'  {row["track"]} / {inserts} — {labels[row["decision"]]}.')
            if row["reasons"]:
                print("   ", " ".join(REASONS[why] for why in row["reasons"]))
                if len(row["tracks"]) > 1:
                    print("    Затронуты", ", ".join(row["tracks"]))
            else:
                print(f'    Возможная экономия процессов — {row["potential_workers_saved"]}. '
                      f'При сбое прервутся все {len(row["slots"])} вставки этого участка.')
                if "summary" in row:
                    a, b = row["summary"]["A"], row["summary"]["B"]
                    print(f'    Отдельно → вместе. Худший p99,9 цикла {a["worst_p999_ns"]/1000:.3f} → '
                          f'{b["worst_p999_ns"]/1000:.3f} мкс. Пик PSS {a["peak_pss_kib"]} → '
                          f'{b["peak_pss_kib"]} КиБ.')
    if "reference" in report:
        ref = report["reference"]
        print("\nКонтроль 47, четыре Gain. Объединение отклонено. Разницы указаны для общего хоста "
              "относительно отдельных, плюс означает замедление.")
        for family in ref["paced"]["families"]:
            for c in family["conditions"]:
                series = c["pairs"][0]["input"] + 1
                delays = ", ".join(f'{p["delta"]["p999_ns"] / 1000:+.3f}' for p in c["pairs"])
                print(f'  Серия {series}. Пропуски срока отдельно/вместе {c["misses"]["A"]}/{c["misses"]["B"]}. '
                      f'p99,9 цикла {delays} мкс.')
        print("  На блок есть 2,667 мс. Пропуск срока создаёт риск щелчка. Фактические срывы устройства неизвестны.")
        print("  p99,9 показывает границу для 999 из 1000 блоков. Редкие задержки могут расти даже при снижении медианы.")
        print("  Без пауз между блоками, медиана и p99,9 обработки в мкс")
        for r in ref["unpaced"]:
            print(f'    {r["delta_ns"]["p50"]/1000:+.3f} и {r["delta_ns"]["p999"]/1000:+.3f}')
        print("  Медиана не гарантирует чистый дубль. Не хватает длинных серий с GUI и проверки DSP.")


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--example", action="store_true", help="встроенный пример озвучки")
    parser.add_argument("--failed", metavar="SLOT", help="смоделировать отказ вставки")
    parser.add_argument("--box", type=Path, help="повторно проверить контрольные отчёты поставки 47")
    parser.add_argument("--json", action="store_true", help="показать все поля плана")
    args = parser.parse_args(argv)
    try:
        raw = (Path(__file__).with_name("group_strategy_example.json").read_bytes() if args.example
               else sys.stdin.buffer.read(he.MAX_INPUT + 1))
        g.require(len(raw) <= he.MAX_INPUT, "Превышено 128 МиБ")
        report = strategy(json.loads(raw.decode("utf-8"), object_pairs_hook=g.unique), args.failed)
        if args.box:
            report["reference"] = reference(args.box)
        if args.json:
            print(he.canonical(report).decode())
        else:
            explain(report)
    except (ValueError, TypeError, KeyError, IndexError, AttributeError, OSError, RecursionError) as exc:
        parser.error(str(exc))
    return 0


if __name__ == "__main__":
    sys.exit(main())
