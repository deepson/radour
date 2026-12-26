#!/usr/bin/python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Read-only preflight for a two-insert dual_session test. Never load a plugin."""
import argparse
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import re
import stat
from xml.etree import ElementTree as ET


def require(ok, message):
    if not ok:
        raise ValueError(message)


def fields(obj, *names):
    require(type(obj) is dict and set(obj) == set(names), "Неверные поля плана или привязки")


def absolute(value):
    require(type(value) is str and value.startswith("/") and not value.startswith("//")
            and not any(ord(c) < 32 for c in value), "Нужен абсолютный путь")
    path = PurePosixPath(value)
    require(path != PurePosixPath("/") and str(path) == value and ".." not in path.parts,
            "Неоднозначный путь")
    return path


def uid(value):
    require(type(value) is int and -(2**31) <= value < 2**32 and value != 0, "Некорректный VST2 ID")
    return value % 2**32


def signed(value):
    return value if value < 2**31 else value - 2**32


def digest(body):
    # The exact serialization used by dawlab-pair-windows, including ASCII escaping.
    return hashlib.sha256(json.dumps(body, sort_keys=True).encode()).hexdigest()


def inventory(report):
    fields(report, "ok", "dry_run", "schema", "mode", "root", "runtime", "profiles", "sha256")
    require(report["ok"] is True and report["dry_run"] is True and type(report["schema"]) is int
            and report["schema"] == 1 and report["mode"] == "paired-vst2", "Нужен успешный просмотр пары VST2")
    absolute(report["root"])
    runtime = report["runtime"]
    require(type(runtime) is dict and {"WINELOADER", "WINESERVER"} <= runtime.keys()
            and "WINEPREFIX" not in runtime and all(type(k) is str and k.startswith("WINE")
            and type(v) is str for k, v in runtime.items()), "Нужен общий Wine без WINEPREFIX")
    absolute(runtime["WINELOADER"])
    absolute(runtime["WINESERVER"])
    profiles = report["profiles"]
    require(type(profiles) is list and len(profiles) == 2, "Ожидаются два профиля")
    found, prefixes = {}, []
    for profile in profiles:
        fields(profile, "prefix", "modules", "revision")
        prefix = absolute(profile["prefix"])
        require(not any(prefix.is_relative_to(p) or p.is_relative_to(prefix) for p in prefixes),
                "Повтор или вложенные префиксы")
        prefixes.append(prefix)
        require(type(profile["revision"]) is str and re.fullmatch("[0-9a-f]{64}", profile["revision"]),
                "Некорректная ревизия профиля")
        modules = profile["modules"]
        require(type(modules) is list and len(modules) == 1, "Нужен один модуль на профиль")
        module = modules[0]
        fields(module, "dll", "ids")
        dll = absolute(module["dll"])
        require(dll.is_relative_to(prefix / "drive_c") and dll.suffix.lower() == ".dll",
                "DLL вне указанного префикса")
        ids = module["ids"]
        require(type(ids) is list and len(ids) == 1, "Нужен ровно один ID на DLL")
        key = uid(ids[0])
        require(key not in found, f"Повторный VST2 ID {key}")
        found[key] = (prefix, dll)
    body = {k: v for k, v in report.items() if k not in ("ok", "dry_run", "sha256")}
    require(digest(body) == report["sha256"], "Неверная контрольная сумма плана")
    return found


def session_ids(raw):
    require(type(raw) is bytes and 0 < len(raw) <= 8 * 1024**2, "Неверный размер снимка")
    xml = raw.decode("utf-8")
    require("<!" not in xml and "\x00" not in xml, "Недопустимая декларация XML")
    try:
        root = ET.fromstring(xml)
    except ET.ParseError as exc:
        raise ValueError("Повреждён XML сессии") from exc
    require(root.tag == "Session" and len(root.findall("Routes")) == 1, "Нет однозначного списка дорожек")
    result, inserts, names = {}, set(), set()
    for route in root.findall("Routes/Route"):
        name = route.get("name")
        require(name and name not in names, "Неоднозначное имя дорожки")
        names.add(name)
        for fx in route.findall("Processor"):
            if fx.get("type") != "lxvst":
                continue
            text = fx.get("unique-id", "")
            require(re.fullmatch(r"-?[1-9][0-9]{0,9}", text) and -(2**31) <= int(text) < 2**31,
                    "Нужен точный знаковый ID Ardour, поиск по имени запрещён")
            ident = fx.get("id")
            require(name not in result and ident and ident not in inserts and fx.get("count") == "1",
                    "Неоднозначная вставка VST2")
            inserts.add(ident)
            result[name] = uid(int(text))
    all_vst = [p for p in root.iter("Processor") if p.get("type") in ("lxvst", "windows-vst", "mac-vst", "vst")]
    require(len(all_vst) == len(result) == 2, "Нужны две явные вставки LXVST на разных дорожках")
    return result


def check(report, approved, session=None):
    """Compare a fresh dry run with independent expectations before create/load_session."""
    found = inventory(report)
    fields(approved, "sha256", "routes")
    routes = approved["routes"]
    require(type(routes) is dict and len(routes) == 2, "Нужны две привязки дорожек")
    expected = {}
    for name, binding in routes.items():
        fields(binding, "prefix", "dll", "id")
        key = uid(binding["id"])
        require(type(name) is str and name.strip() and key not in expected.values(),
                "Неоднозначная привязка дорожки")
        require(found.get(key) == (absolute(binding["prefix"]), absolute(binding["dll"])),
                f"Изменились ID, префикс или полный путь DLL дорожки {name}")
        expected[name] = key
    require(report["sha256"] == approved["sha256"], "Изменился план пары, повторите просмотр")
    if session is not None:
        require(session_ids(session) == expected, "Снимок не соответствует привязкам VST2")
    return {name: signed(key) for name, key in expected.items()}


def unique(items):
    result = dict(items)
    require(len(result) == len(items), "Повтор ключа JSON")
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--plan", type=Path, required=True)
    parser.add_argument("--approved", type=Path, required=True)
    parser.add_argument("--session", type=Path)
    args = parser.parse_args()
    try:
        def read(path):
            with os.fdopen(os.open(path, os.O_RDONLY | os.O_NONBLOCK | os.O_NOFOLLOW), "rb") as stream:
                info = os.fstat(stream.fileno())
                require(stat.S_ISREG(info.st_mode) and info.st_size <= 8 * 1024**2, "Нужен обычный файл до 8 МиБ")
                raw = stream.read(info.st_size + 1)
                require(len(raw) == info.st_size, "Размер файла изменился")
            return raw
        plan, approved = [json.loads(read(p), object_pairs_hook=unique) for p in (args.plan, args.approved)]
        ids = check(plan, approved, read(args.session) if args.session else None)
        print(json.dumps(dict(ok=True, ids=ids, sha256=plan["sha256"]), ensure_ascii=False))
    except (OSError, ValueError, RecursionError) as error:
        print(json.dumps(dict(ok=False, error=str(error)), ensure_ascii=False))
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
