#!/usr/bin/python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Read-only comparison of two Studio dry runs. No launch or plugin discovery."""
import argparse
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import re
import stat


def require(condition, message):
    if not condition:
        raise ValueError(message)


def path(value):
    require(type(value) is str and value.startswith("/") and not value.startswith("//")
            and value.isprintable() and not set(":;").intersection(value), "Нужен абсолютный путь без разделителей PATH")
    result = PurePosixPath(value)
    require(result.parts != ("/",) and ".." not in result.parts and str(result) == value,
            "Неоднозначный путь профиля")
    return result


def profile(report):
    """Project only the Wine keys emitted by launch_windows.prepare."""
    require(type(report) is dict and report.get("ok") is True and report.get("dry_run") is True
            and type(report.get("schema")) is int and report["schema"] == 1,
            "Нужен успешный JSON dawlab-launch-windows --dry-run")
    revision = report.get("sha256")
    require(type(revision) is str and re.fullmatch("[a-f0-9]{64}", revision), "Нет SHA-256 ревизии")
    root, prefix, wine = (path(report.get(key)) for key in ("root", "prefix", "wine"))
    require(wine.name in ("wine", "wine64"), "Для пары нужен Wine. Proton в этот опыт не входит")
    scan, env = report.get("scan"), report.get("environment")
    require(type(scan) is dict and set(scan) == {"vst2"} and type(report.get("plugins")) is int
            and report["plugins"] > 0, "Нужен отдельный профиль только с VST2")
    folder = path(scan["vst2"])
    require(type(env) is dict and env.get("WINEPREFIX") == str(prefix)
            and env.get("DAWLAB_WINDOWS_VST2") == str(folder)
            and env.get("DAWLAB_YABRIDGE_LIBDIR") == str(root / "runtime/yabridge"),
            "Префикс, каталог VST2 или мост не соответствует профилю")
    runtime = {k: v for k, v in env.items() if k.startswith("WINE") and k != "WINEPREFIX"}
    required = {"WINELOADER", "WINESERVER", "WINEDEBUG"}
    require(required <= runtime.keys() <= required | {"WINEDLLOVERRIDES"} and runtime["WINEDEBUG"] == "-all",
            "Неподдерживаемые параметры Wine")
    loader, server = (path(runtime[k]) for k in ("WINELOADER", "WINESERVER"))
    require(loader.name in ("wine", "wine64") and server.name in ("wineserver", "wineserver64")
            and loader.parent == server.parent, "Загрузчик и wineserver должны быть из одного каталога")
    if "WINEDLLOVERRIDES" in runtime:
        overrides = runtime["WINEDLLOVERRIDES"]
        require(type(overrides) is str and overrides.endswith("=n")
                and set(overrides[:-2].split(",")) <= {"d3d8", "d3d9", "d3d10core", "d3d11", "dxgi", "d3d12", "d3d12core"},
                "Неизвестные переопределения DLL")
    return dict(root=str(root), prefix=str(prefix), wine=str(wine), folder=str(folder),
                revision=revision, plugins=report["plugins"], runtime=runtime)


def plan(first, second):
    rows = [profile(first), profile(second)]
    a, b = rows
    require(a["root"] == b["root"], "Профили из разных установок Studio")
    for key in ("prefix", "folder"):
        p, q = (path(row[key]) for row in rows)
        require(not p.is_relative_to(q) and not q.is_relative_to(p), "Совпадающие или вложенные каталоги пары")
    # In the installed pair helper --wine is shared, even for two aliases.
    compatible = a["wine"] == b["wine"] and a["runtime"] == b["runtime"]
    if compatible:
        message = "Окружение Wine совпадает. Перед запуском проверьте пару и ID через dawlab-pair-windows."
    elif a["wine"] == b["wine"]:
        message = "Один путь Wine имеет разные настройки или бинарники. Повторите проверку обоих профилей."
    else:
        message = ("Выбраны разные пути Wine. Штатный запуск пары принимает один Wine. "
                   "Открывайте профили раздельно или выберите уже проверенную пару с одним Wine.")
    data = json.dumps(rows, sort_keys=True, separators=(",", ":")).encode()
    return dict(schema=1, dry_run=True, compatible=compatible, message=message, rows=rows,
                sha256=hashlib.sha256(data).hexdigest())


def _verified(reports, files):
    require(type(reports) in (tuple, list) and len(reports) == 2, "Нужны два отчёта Studio")
    current = plan(*reports)
    a, b = current["rows"]
    require(a["plugins"] == b["plugins"] == 1, "Прототип проверяет одну DLL на префикс")
    same_loader = a["runtime"]["WINELOADER"] == b["runtime"]["WINELOADER"]
    same_server = a["runtime"]["WINESERVER"] == b["runtime"]["WINESERVER"]
    require(same_loader == same_server and (a["wine"] != b["wine"] or same_loader),
            "Неоднозначная пара Wine и wineserver")
    require(type(files) is dict and all(type(v) is str and re.fullmatch("[0-9a-f]{64}", v)
                                        for v in files.values()), "Нет контрольных сумм файлов")
    expected = set()
    for row in current["rows"]:
        runtime = row["runtime"]
        expected.update((runtime["WINELOADER"], runtime["WINESERVER"]))
        folder = path(row["prefix"]) / "drive_c"
        dlls = [f for f in files if path(f).suffix == ".dll" and path(f).is_relative_to(folder)]
        require(len(dlls) == 1, "Нужна одна проверенная DLL на префикс")
        expected.add(dlls[0])
    require(expected == set(files), "Состав проверенных файлов изменился")
    pin = hashlib.sha256(json.dumps([current["sha256"], files], sort_keys=True).encode()).hexdigest()
    return current["rows"], pin


def bind(reports, files):
    """Pin one verified DLL per prefix plus both loader/server pairs. No file I/O."""
    return _verified(reports, files)[1]


def child_environment(reports, files, approved, prefix, *, dll=None):
    """Child-only overlay. The caller must independently verify the approved files."""
    rows, pin = _verified(reports, files)
    require(pin == approved, "Изменился план, повторите просмотр")
    row = next((r for r in rows if r["prefix"] == prefix), None)
    require(row is not None, "Этот префикс не подтверждён")
    if dll is not None:
        target = path(dll)
        require(target.is_relative_to(path(prefix) / "drive_c") and target.suffix == ".dll"
                and dll in files, "DLL отсутствует в проверенном профиле")
    runtime = row["runtime"]
    return dict(runtime, WINEPREFIX=prefix, PATH=str(path(runtime["WINELOADER"]).parent))


def unique(items):
    obj = dict(items)
    require(len(obj) == len(items), "Повтор ключа JSON")
    return obj


def read(file):
    with os.fdopen(os.open(file, os.O_RDONLY | os.O_NONBLOCK | os.O_NOFOLLOW), "rb") as stream:
        info = os.fstat(stream.fileno())
        require(stat.S_ISREG(info.st_mode) and info.st_size <= 1024**2, "Нужен обычный JSON до 1 МиБ")
        raw = stream.read(info.st_size + 1)
        require(len(raw) == info.st_size, "Файл изменился")
    return json.loads(raw, object_pairs_hook=unique)


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("reports", type=Path, nargs=2)
    args = parser.parse_args()
    try:
        result = plan(*(read(file) for file in args.reports))
        print(json.dumps(result, ensure_ascii=False))
        return 0 if result["compatible"] else 1
    except (OSError, ValueError, RecursionError) as error:
        print(json.dumps(dict(compatible=False, error=str(error)), ensure_ascii=False))
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
