#!/usr/bin/python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Рекомендация для подтверждённого набора сохранённых синтетических снимков. Только чтение."""
import argparse
from collections import defaultdict
from copy import deepcopy
import hashlib
import json
import os
from pathlib import Path
import re
import stat
import sys
import tomllib
from uuid import UUID
from xml.etree.ElementTree import ParseError

if __package__ and "." in __package__:
    from . import session_graph
    from .. import group_strategy as strategy
else:
    here = Path(__file__).resolve().parent
    sys.path[:0] = [str(here), str(here.parent)]
    import session_graph
    import group_strategy as strategy

h, g = strategy.he, strategy.g
check = g.require
PROFILE = ("id", "name", "source_pin", "environment_sha256", "host", "runtime", "prefix",
           "rate", "block", "max_instances", "modules")
ASSURANCES = {"exclusive_project", "exclusive_snapshots", "complete_registry", "no_other_rules",
              "transport_stopped", "record_disarmed", "monitoring_off"}


def read(path, pin, limit=1024**2):
    strategy.digest(pin)
    check(path.absolute() == path.resolve(), "Ссылки или неоднозначный путь")
    with os.fdopen(os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK), "rb") as stream:
        info = os.fstat(stream.fileno())
        check(stat.S_ISREG(info.st_mode) and info.st_nlink == 1, "Нужен обычный файл без ссылок")
        raw = stream.read(limit + 1)
    check(len(raw) <= limit and hashlib.sha256(raw).hexdigest() == pin, f"Не совпал SHA-256 {path.name}")
    return raw


def decode(raw):
    return json.loads(raw.decode("utf-8"), object_pairs_hook=g.unique)


def audit_rules(raw, modules):
    """Only exact literal sections in a complete snapshot of an ungrouped scan root."""
    rules = tomllib.loads(raw.decode("utf-8"))
    for path, options in rules.items():
        check(path in modules and type(options) is dict, "Обнаружена маска, каталог или чужая секция TOML")
        if "group" in options:
            check(type(options["group"]) is str and options["group"].strip(), "Опасная пустая группа")
            raise ValueError("Исходный профиль уже объединяет плагины")
    expected = {p: m.get("options", {}) for p, m in modules.items()}
    check(h.canonical(rules) == h.canonical(expected), "Не совпали пути или параметры yabridge.toml")


def registry_for(manifest, directory):
    p = manifest["profile"]
    g.fields(p, PROFILE)
    modules = p["modules"]
    check(type(modules) is dict and modules, "Нет модулей")
    g.fields(manifest["registry"], modules)
    formats, lookup, identities = defaultdict(dict), {}, set()
    for path, mod in modules.items():
        fmt = g.plugin_format(path)
        check(fmt in ("vst2", "vst3"), "Поддерживаются только VST2/VST3")
        formats[fmt][path] = mod
        uid = g.text(manifest["registry"][path])
        if fmt == "vst2":
            check(re.fullmatch("-?[1-9][0-9]{0,9}", uid) and -2**31 <= int(uid) < 2**31, "Неверный VST2 ID")
            key = "lxvst", uid
        else:
            check(re.fullmatch("[0-9A-F]{32}", uid) and uid != "0" * 32, "Нужен канонический VST3 ID")
            key = "vst3", uid
        check(key not in lookup, "Неоднозначный UID в профиле")
        lookup[key] = path
        keys = strategy.identities(mod)
        check(identities.isdisjoint(keys), "Неоднозначная DLL, цель или ID модуля")
        identities.update(keys)
    g.fields(manifest["configs"], formats)
    for fmt, subset in formats.items():
        raw = read(directory / (fmt + ".yabridge.toml"), manifest["configs"][fmt])
        audit_rules(raw, subset)
    return lookup


def extract(path, pin):
    manifest = decode(read(path, pin))
    g.fields(manifest, ("schema_version", "uuid", "profile", "snapshots", "registry", "configs", "confirmed"))
    g.integer(manifest["schema_version"], 1, 1)
    g.fields(manifest["confirmed"], ASSURANCES)
    for flag in sorted(ASSURANCES):
        check(manifest["confirmed"][flag] is True, f"Не подтверждены условия профиля или остановки записи ({flag})")
    uuid = g.text(manifest["uuid"])
    check(str(UUID(uuid)) == uuid, "Неверный UUID проекта")
    registry = registry_for(manifest, path.parent)
    saved, profile = manifest["snapshots"], manifest["profile"]
    check(type(saved) is dict and 1 <= len(saved) <= 16, "Нужны 1–16 снимков")
    graphs, owners, excluded = {}, defaultdict(set), defaultdict(set)
    seen = set()
    for name, sha in sorted(saved.items()):
        check(re.fullmatch(r"[\w-]{1,96}\.ardour", name), "Нужно локальное имя снимка")
        raw = read(path.parent / name, sha)
        check(sha not in seen, "Повтор снимка")
        seen.add(sha)
        graph = session_graph.parse(raw, uuid, profile["rate"], registry)
        graphs[name] = graph
        for wrapper, routes in graph["owners"].items():
            owners[wrapper].update(routes)
            for rid in routes:
                excluded[wrapper].update(graph["protected"].get(rid, ()))
    for wrapper, routes in owners.items():
        if len(routes) > 1:
            excluded[wrapper].add("один путь на разных маршрутах")
    inputs = {}
    for name, graph in graphs.items():
        p = deepcopy(profile)
        for wrapper, why in excluded.items():
            if why and p["modules"][wrapper]["state"] == "ready":
                p["modules"][wrapper]["state"] = "isolated"
        tracks = p["tracks"] = []
        has_sc = any(edge["sidechain_slot"] for edge in graph["edges"])
        for rid, route in graph["routes"].items():
            for n, slots in enumerate(route["blocks"]):
                if not slots:
                    continue
                section = f"{rid}/{n}"
                binding = h.digest(dict(project=pin, snapshot=saved[name], section=section,
                                        edges=graph["edges"], schema=1))
                tracks.append(dict(id=section, name=route["name"], slots=slots, usage="playback",
                                   features=["sidechain"] if has_sc else [], graph_sha256=binding))
        check(tracks, f"В {name} нет проверяемых вставок")
        inputs[name] = dict(schema_version=1, profiles=[p])
    return inputs, graphs, {p: sorted(why) for p, why in sorted(excluded.items()) if why}


def partition(chains):
    # Compare ordered paths and multiplicity, independent of graph-specific group names.
    return sorted(tuple(c["members"]) for c in chains.values())


def decide(path, pin, evidence=None, *, transport=None):
    inputs, graphs, excluded = extract(path, pin)
    if evidence is not None:
        g.fields(evidence, ("project_sha256", "snapshots"))
        check(evidence["project_sha256"] == pin, "Доказательства другого проекта")
        g.fields(evidence["snapshots"], inputs)
    details, proposed, problems = {}, [], []
    if transport != "stopped":
        problems.append("Транспорт не подтверждён как остановленный без записи, подготовки и мониторинга.")
    for name, data in inputs.items():
        if evidence is not None:
            receipt = evidence["snapshots"][name]
            g.fields(receipt, ("bundle", "safety"))
            data["profiles"][0].update(receipt)
        profile, = strategy.strategy(data)["profiles"]
        inv = profile["measurement_inventory"]
        groups = partition(inv["chains"])
        proposed.append(groups)
        rows = profile["segments"]
        requests = {r["chain"]: dict(graph_sha256=r["graph_sha256"], features=r["features"],
                                     slots=[slot["id"] for slot in r["slots"]], section=r["track_id"])
                    for r in rows if "chain" in r}
        details[name] = dict(edges=graphs[name]["edges"], inventory=inv, requests=requests,
                             explanation=profile["explanation"], decision=profile["decision"],
                             segments=rows)
        if not groups:
            problems.append(f"{name} — нет допустимых участков")
        elif evidence is not None and profile["decision"] != "review":
            problems.append(f'{name} — {profile["explanation"]}')
    if any(groups != proposed[0] for groups in proposed[1:]):
        problems.append("Разбиение различается между снимками. Правило по пути действует на весь профиль.")
    if evidence is None:
        problems.append("Нет подтверждённых серий и проверок восстановления для всего проекта.")
    return dict(schema_version=1, project_sha256=pin, transport=transport, auto_grouping_allowed=False,
                decision="blocked" if problems else "recommend", problems=problems, excluded=excluded,
                recommended_paths=[] if problems else [list(group) for group in proposed[0]], snapshots=details)


def explain(result):
    print("Только рекомендация. Сессия и настройки хоста не меняются.")
    for name, item in result["snapshots"].items():
        print(f'{name} — {item["explanation"]}')
        for edge in item["edges"]:
            if edge["sidechain_slot"]:
                print(f'  Управляющий сигнал с маршрута {edge["source"]} на вставку {edge["sidechain_slot"]}.')
        for row in item["segments"]:
            if "chain" in row:
                action = "Проверенная группа" if result["recommended_paths"] else "Участок для проверки"
                print(f'  {row["track"]}. {action} — ' + " → ".join(s["name"] for s in row["slots"]))
            else:
                path = row["slots"][0]["module"]
                reasons = result["excluded"].get(path) or [strategy.REASONS[r] for r in row["reasons"]]
                print(f'  {row["track"]}. {path} отдельно — ' + ", ".join(reasons))
    for issue in result["problems"]:
        print("Отказ —", issue)
    for paths in result["recommended_paths"]:
        print("Рекомендовано для всех снимков —", " → ".join(paths))
        print("При сбое хоста все перечисленные вставки могут прерваться одновременно.")


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("project", type=Path)
    parser.add_argument("--confirm", required=True, help="заранее подтверждённый SHA-256 описания проекта")
    parser.add_argument("--transport", choices=("stopped", "playing", "armed", "recording", "monitoring"),
                        help="текущее состояние, stopped подтверждает также снятие с записи и отключение мониторинга")
    parser.add_argument("--evidence", type=Path)
    parser.add_argument("--evidence-sha256")
    parser.add_argument("--json", action="store_true")
    args = parser.parse_args(argv)
    try:
        check((args.evidence is None) == (args.evidence_sha256 is None), "Нужны файл доказательств и его SHA-256")
        evidence = None if args.evidence is None else decode(read(args.evidence, args.evidence_sha256, h.MAX_INPUT))
        result = decide(args.project, args.confirm, evidence, transport=args.transport)
    except (ValueError, KeyError, TypeError, AttributeError, OSError, ParseError, RecursionError) as exc:
        parser.error(f"Рекомендация запрещена. {exc}")
    if args.json:
        print(h.canonical(result).decode("utf-8"))
    else:
        explain(result)
    return 0 if result["decision"] == "recommend" else 1


if __name__ == "__main__":
    sys.exit(main())
