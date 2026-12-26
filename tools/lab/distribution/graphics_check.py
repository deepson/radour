#!/usr/bin/python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""File-only check for the optional x64 Direct3D path. No GPU or loader calls."""
import argparse
import json
import os
from pathlib import Path
import re
import stat
import struct
import sys


LIBS = ("/usr/lib/x86_64-linux-gnu", "/lib/x86_64-linux-gnu", "/usr/lib64",
        "/lib64", "/usr/lib", "/lib", "/usr/local/lib")
ICDS = ("/etc/vulkan/icd.d", "/usr/local/etc/vulkan/icd.d",
        "/usr/local/share/vulkan/icd.d", "/usr/share/vulkan/icd.d")
WINE = "runtime/wine/lib/wine/"
UNIX = WINE + "x86_64-unix/"
BACKENDS = ("winex11.so", "winewayland.so")
ACCESS = {
    "unknown": "Права на видеокарту не проверены. Если окно не открывается, проверьте доступ сеанса к GPU.",
    "denied": "По данным вызывающей программы доступ к GPU запрещён. Проверьте права сеанса и ограничения контейнера.",
    "absent": "По данным вызывающей программы GPU не виден. Проверьте доступность устройства в этом сеансе.",
    "allowed": "Вызывающая программа сообщила о доступе к GPU.",
}
LIMITS = ("Проверены файлы в системных каталогах и заголовки x86-64. Wine и Vulkan не запускались. "
          "Версия из описания драйвера не подтверждает возможности видеокарты или работу окна.")
OVERRIDES = ("VK_DRIVER_FILES", "VK_ICD_FILENAMES", "VK_ADD_DRIVER_FILES", "VK_LOADER_DRIVERS_SELECT",
             "VK_LOADER_DRIVERS_DISABLE", "VK_LOADER_DRIVERS_FORCE_SELECT", "LD_LIBRARY_PATH", "LD_PRELOAD")


class Problem(ValueError):
    def __init__(self, code, message):
        super().__init__(message)
        self.code = code


def regular(path, roots):
    target = path.resolve(strict=True)
    if not any(target.is_relative_to(base) for base in roots) or not stat.S_ISREG(target.stat().st_mode):
        raise Problem("outside", f"{path.name} вне проверяемых каталогов или не является обычным файлом.")
    return target


def binary(path, roots, dll=False, external=False):
    target = regular(path, roots)
    with target.open("rb") as stream:
        head = stream.read(64)
        if dll:
            if len(head) == 64 and head[:2] == b"MZ":
                if external and b"Wine builtin DLL" in stream.read(64):
                    raise Problem("builtin", f"{path.name} — встроенная DLL Wine вместо внешней библиотеки.")
                stream.seek(struct.unpack_from("<I", head, 60)[0])
                pe = stream.read(26)
                if (len(pe) == 26 and pe[:6] == b"PE\0\0\x64\x86" and pe[24:] == b"\x0b\x02"
                        and pe[23] & 0x20 and 0 < int.from_bytes(pe[6:8], "little") <= 96):
                    return target
        elif (len(head) == 64 and head[:7] == b"\x7fELF\x02\x01\x01"
              and head[16:20] == b"\x03\0\x3e\0"):
            offset = struct.unpack_from("<Q", head, 32)[0]
            size, count = struct.unpack_from("<HH", head, 54)
            if size == 56 and 0 < count <= 1024 and 64 <= offset <= target.stat().st_size - size * count:
                stream.seek(offset)
                if any(stream.read(size)[:4] == b"\x02\0\0\0" for _ in range(count)):
                    return target
    raise Problem("arch", f"{path.name} повреждён или не подходит для x86-64. Нужна 64-разрядная библиотека.")


def library(name, dirs, manifest=None):
    if not isinstance(name, str) or not name or "\0" in name or name in (".", ".."):
        raise ValueError()
    if "/" in name:
        path = Path(name)
        if not path.is_absolute():
            path = manifest.parent / path
        path = Path(os.path.normpath(path))
        if not any(path.is_relative_to(base) for base in dirs):
            raise Problem("outside", "Путь ICD вне проверяемых каталогов системных библиотек.")
        choices = [path]
    else:
        choices = [base / name for base in dirs]
    problem = None
    for path in choices:
        try:
            return binary(path, dirs)
        except FileNotFoundError:
            continue
        except Problem as exc:
            problem = exc
    raise problem or Problem("missing", f"Не найдена библиотека {Path(name).name}.")


def failure(exc):
    if isinstance(exc, Problem):
        return exc.code, str(exc)
    if isinstance(exc, PermissionError):
        return "permission", "Нет прав на чтение файла или проход по каталогу."
    if isinstance(exc, FileNotFoundError):
        return "missing", "Файл отсутствует."
    if isinstance(exc, (OSError, RuntimeError)):
        return "read", "Не удалось прочитать файл или ссылку."
    return "invalid", "Некорректное описание драйвера Vulkan (ICD)."


def driver(path, dirs, icds):
    row = {"manifest": path.name}
    try:
        file = regular(path, icds)
        if file.stat().st_size > 65536:
            raise ValueError()
        data = json.loads(file.read_text(encoding="utf-8-sig"))
        if not re.fullmatch(r"1\.\d+\.\d+", str(data["file_format_version"])):
            raise ValueError()
        icd = data["ICD"]
        api = icd["api_version"]
        if not isinstance(api, str) or not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", api):
            raise ValueError()
        row["api"] = api
        if str(icd.get("library_arch", "64")) != "64":
            raise Problem("arch", "Описание ICD рассчитано на другую разрядность. Нужен драйвер x86-64.")
        lib = library(icd["library_path"], dirs, path)
        row["library"] = str(lib)
        if tuple(map(int, api.split("."))) < (1, 3, 0):
            raise Problem("api", "ICD заявляет Vulkan ниже 1.3. Обновите драйвер для DXVK 2.7 и vkd3d-proton 3.2.")
        if re.search(r"lvp|lavapipe|swiftshader", lib.name.lower()):
            raise Problem("software", "Обнаружен программный Vulkan. Аппаратное ускорение не подтверждено.")
        row.update(code="candidate", message="Есть 64-разрядный кандидат Vulkan 1.3+.")
    except (OSError, RuntimeError, ValueError, KeyError, TypeError) as exc:
        row["code"], row["message"] = failure(exc)
    return row


def selected(dxvk, vkd3d):
    paths = [UNIX + name + ".so" for name in ("ntdll", "win32u", "winevulkan")]
    paths += [WINE + "x86_64-windows/" + name + ".dll" for name in ("vulkan-1", "winevulkan")]
    names = ("dxgi", "d3d8", "d3d9", "d3d10core", "d3d11") if dxvk else ("dxgi",)
    paths += ["runtime/dxvk/x64/" + name + ".dll" for name in names]
    if vkd3d:
        paths += ["runtime/vkd3d-proton/x64/" + name + ".dll" for name in ("d3d12", "d3d12core")]
    return paths


def check(root, *, dxvk=False, vkd3d=False, render_access="unknown", environ=None,
          lib_dirs=LIBS, icd_dirs=ICDS):
    """Check selected x64 libraries. No flags means both stacks. Never infer GPU access."""
    if render_access not in ACCESS:
        raise ValueError("render_access")
    if not dxvk and not vkd3d:
        dxvk = vkd3d = True
    env = os.environ if environ is None else environ
    errors, warnings, drivers = [], [], []
    report = dict(schema=1, dry_run=True, ready=None, limits=LIMITS, errors=errors,
                  warnings=warnings, drivers=drivers, render_access=render_access,
                  dxvk=dxvk, vkd3d=vkd3d, loader=None, files=selected(dxvk, vkd3d))
    try:
        root = Path(root).resolve(strict=True)
        dirs = list(dict.fromkeys(p for d in lib_dirs for p in (Path(d), Path(d).resolve())))
        icds = list(dict.fromkeys(Path(d).resolve() for d in icd_dirs))
    except (OSError, RuntimeError, ValueError) as exc:
        return dict(report, ok=False, code="root", message="Проверьте каталоги Studio и системы. " + failure(exc)[1])
    backends = []
    for name in BACKENDS:
        try:
            binary(root / UNIX / name, [root])
            backends.append(name)
        except (OSError, RuntimeError, ValueError) as exc:
            warnings.append(name + " — " + failure(exc)[1])
    report["backends"] = backends
    if not backends:
        errors.append(dict(code="no_backend", message="В комплекте недоступны оба модуля Wine для X11 и Wayland."))
    for name in report["files"]:
        try:
            binary(root / name, [root], name.endswith(".dll"), not name.startswith(WINE))
        except (OSError, RuntimeError, ValueError) as exc:
            code, msg = failure(exc)
            errors.append(dict(code="bundle_" + code, message=f"{name} — {msg} Проверьте комплект Studio."))
    try:
        report["loader"] = str(library("libvulkan.so.1", dirs))
    except (OSError, RuntimeError, ValueError) as exc:
        code, msg = failure(exc)
        errors.append(dict(code="loader_" + code, message=msg + " Проверьте системный загрузчик Vulkan x86-64."))
    for folder in icds:
        try:
            for path in sorted(folder.iterdir()):
                if path.suffix == ".json":
                    drivers.append(driver(path, dirs, icds))
        except FileNotFoundError:
            continue
        except OSError as exc:
            code, msg = failure(exc)
            drivers.append(dict(manifest=str(folder), code=code, message=msg))
    if not any(d["code"] == "candidate" for d in drivers):
        reason = "В системных каталогах нет описаний Vulkan (ICD)." if not drivers else drivers[0]["message"]
        errors.append(dict(code="no_driver", message=reason + " Проверьте 64-разрядный Vulkan-драйвер своей видеокарты."))
    if render_access in ("denied", "absent"):
        errors.append(dict(code="gpu_" + render_access, message=ACCESS[render_access]))
    elif render_access == "unknown":
        warnings.append(ACCESS[render_access])
    report["overrides"] = [name for name in OVERRIDES if env.get(name)]
    if report["overrides"]:
        warnings.append("На выбор библиотек могут влиять переменные процесса. Их пути не проверялись.")
    return dict(report, ok=not errors, **(errors[0] if errors else dict(
        code="files_found", message="Файлы графического стека найдены. Работа GPU не проверена.")))


def main(argv=None):
    parser = argparse.ArgumentParser(description="Проверка графики Windows без запуска Wine и обращения к видеокарте.")
    parser.add_argument("--root", type=Path, required=True, help="Каталог Studio")
    parser.add_argument("--dxvk", action="store_true", help="Проверить DXVK (по умолчанию оба режима)")
    parser.add_argument("--vkd3d", action="store_true", help="Проверить vkd3d-proton и DXGI")
    parser.add_argument("--render-access", choices=ACCESS, default="unknown", help="Уже известные сведения от сеанса")
    parser.add_argument("--json", action="store_true")
    args = vars(parser.parse_args(argv))
    json_mode = args.pop("json")
    result = check(**args)
    if json_mode:
        print(json.dumps(result, ensure_ascii=False))
    else:
        print(result["message"])
        for error in result["errors"][1:]:
            print(error["message"])
        for item in result["drivers"]:
            print(item["manifest"], item.get("api", ""), item["message"])
        for note in result["warnings"]:
            print(note)
        print(LIMITS)
    return 0 if result["ok"] else 1


if __name__ == "__main__":
    sys.exit(main())
