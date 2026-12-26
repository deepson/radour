#!/usr/bin/python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Read-only preflight for Studio's installer. No subprocess, prefix creation or GPU calls."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import runpy
import stat
import struct
import sys


DXVK = ("d3d8", "d3d9", "d3d10core", "d3d11", "dxgi")
VKD3D = ("d3d12", "d3d12core")
MARKER = ".dawlab-wine.json"
LIMITS = ("Проверены только файлы. Wine и установщик не запускались. "
          "Совместимость версий, графика и загрузка плагинов не проверены.")


class CompatibilityError(ValueError):
    def __init__(self, code, message):
        super().__init__(message)
        self.code = code


def require(condition, code, message):
    if not condition:
        raise CompatibilityError(code, message)


def absolute(value, label):
    require(isinstance(value, (str, Path)), "path", f"Укажите абсолютный путь к {label}.")
    path = Path(value)
    require(path.is_absolute() and ".." not in path.parts and not str(path).startswith("//")
            and not set(":;").intersection(str(path)) and str(path).isprintable(),
            "path", f"Укажите абсолютный путь к {label} без '..' и разделителей поиска.")
    return path


def plain(path):
    require(path.resolve() == path, "link", f"Выберите физический путь без символических ссылок: {path}")
    return path


def regular(path, code, label):
    require(path.is_file() and not path.is_symlink(), code, f"Нужен обычный файл {label}: {path}")


def executable(path, code, label):
    regular(path, code, label)
    require(os.access(path, os.X_OK) and not path.stat().st_mode & (stat.S_ISUID | stat.S_ISGID),
            code, f"Проверьте права на запуск {label}: {path}")


def elf(path, code, label, *, program=True):
    # The same 64-bit header and program table bounds as windows_vst. No dlopen.
    (executable if program else regular)(path, code, label)
    with path.open("rb") as stream:
        head = stream.read(64)
        size = os.fstat(stream.fileno()).st_size
    require(len(head) == 64 and head[:6] == b"\x7fELF\x02\x01" and head[18:20] == b"\x3e\0",
            code, f"Для {label} нужен Linux ELF x86-64. Проверьте разрядность и путь: {path}")
    kind = struct.unpack_from("<H", head, 16)[0]
    offset = struct.unpack_from("<Q", head, 32)[0]
    length, stride, count = struct.unpack_from("<HHH", head, 52)
    require(kind in (2, 3) and length == 64 and stride == 56 and count > 0
            and 64 <= offset and offset + stride * count <= size,
            code, f"Повреждён заголовок {label}: {path}")
    return path


def wine_pair(root, selected):
    loader = absolute(selected.resolve(), "Wine")
    server = absolute(selected.with_name("wineserver").resolve(), "wineserver")
    if selected == root / "runtime/wine/bin/wine":
        require(all(p.is_relative_to(root / "runtime/wine") for p in (loader, server)),
                "wine", "Ссылка Wine или wineserver выходит за пределы комплекта Studio.")
    require(loader != server and not loader.name.startswith("wineserver")
            and loader.name not in ("wine-preloader", "wine64-preloader")
            and any(re.fullmatch(r"wine(?:64)?(?:[._-].+)?", p.name, re.I) for p in (selected, loader)),
            "wine", "Выберите загрузчик wine или wine64 из комплекта Wine.")
    return elf(loader, "wine", "Wine"), elf(server, "server", "соседнего wineserver")


def proton_pair(script, prefix):
    executable(plain(script), "proton_script", "proton")
    with script.open("rb") as stream:
        header = stream.read(1024 * 1024)
    require(header.startswith(b"#!") and b"STEAM_COMPAT_DATA_PATH" in header,
            "proton_script", "Не распознан скрипт proton. Выберите файл proton из комплекта.")
    require(prefix.name == "pfx" and not prefix.parent.is_relative_to(script.parent)
            and not script.parent.is_relative_to(prefix.parent), "proton_prefix",
            "Для Proton нужен отдельный готовый каталог compatdata/…/pfx.")
    version = prefix.parent / "version"
    regular(version, "proton_version", "version рядом с pfx")
    require(0 < version.stat().st_size <= 4096, "proton_version", "Повреждена метка версии Proton.")
    with version.open("rb") as stream:
        revision = stream.read(4097).decode("utf-8", "replace").strip()
    require(revision and revision.isprintable() and "\ufffd" not in revision,
            "proton_version", "Не распознана метка версии Proton рядом с pfx.")

    # Never mix a new files tree with a possibly stale dist tree.
    bundle = script.parent / "files"
    if not os.path.lexists(bundle):
        bundle = script.parent / "dist"
    binary = plain(bundle / "bin")
    require(binary.is_dir(), "proton_layout", "Рядом с proton нужны files/bin или dist/bin.")
    chosen = binary / ("wine64" if os.path.lexists(binary / "wine64") else "wine")
    loader, server = chosen.resolve(), (binary / "wineserver").resolve()
    require(loader.parent == binary and loader.name in ("wine", "wine64")
            and server.parent == binary and server.name in ("wineserver", "wineserver64"),
            "proton_layout", "Загрузчик и wineserver должны быть в одном комплекте Proton.")
    elf(loader, "wine", "загрузчика Wine из Proton")
    elf(server, "server", "wineserver из Proton")
    dirs = []
    for name in ("lib64/wine", "lib/wine"):
        folder = bundle / name
        if folder.is_dir():
            target = absolute(folder.resolve(), "библиотекам Proton")
            require(target.is_relative_to(bundle), "proton_layout", "Ссылка на библиотеки вне Proton.")
            if target not in dirs:
                dirs.append(target)
    ntdll = next(((p / name).resolve() for p in dirs
                  for name in ("x86_64-unix/ntdll.so", "ntdll.dll.so", "ntdll.so")
                  if (p / name).is_file()), None)
    require(ntdll and ntdll.is_relative_to(bundle) and ntdll.name in ("ntdll.so", "ntdll.dll.so"),
            "proton_layout", "В комплекте Proton не найдена 64-битная Unix-библиотека ntdll.")
    elf(ntdll, "proton_layout", "ntdll из Proton", program=False)
    return loader, server, revision, os.pathsep.join(map(str, dirs))


def graphics(root, dxvk, vkd3d):
    names = []
    for folder, files in (("dxvk", DXVK if dxvk else (("dxgi",) if vkd3d else ())),
                          ("vkd3d-proton", VKD3D if vkd3d else ())):
        base = root / "runtime" / folder
        for name in files:
            path = plain(base / "x64" if (base / "x64").is_dir() else base) / (name + ".dll")
            regular(path, "graphics", folder)
            with path.open("rb") as stream:
                dos = stream.read(64)
                stream.seek(int.from_bytes(dos[60:64], "little"))
                pe = stream.read(26)
            require(len(dos) == 64 and dos[:2] == b"MZ" and len(pe) == 26
                    and pe[:6] == b"PE\0\0\x64\x86" and pe[24:] == b"\x0b\x02"
                    and pe[23] & 0x20, "graphics", f"Нужна библиотека PE32+ x86-64: {path}")
            names.append(name)
    return sorted(names)


def unique(pairs):
    result = {}
    for key, value in pairs:
        require(key not in result, "marker", "Повторный ключ в метке префикса DAW Lab.")
        result[key] = value
    return result


def managed(prefix, loader):
    path = prefix / MARKER
    regular(path, "marker", "метки DAW Lab")
    with path.open("rb") as stream:
        raw = stream.read(32769)
    require(len(raw) <= 32768, "marker", "Слишком большая метка префикса DAW Lab.")
    try:
        info = json.loads(raw.decode("utf-8"), object_pairs_hook=unique)
    except (UnicodeError, json.JSONDecodeError, RecursionError) as error:
        raise CompatibilityError("marker", "Повреждена метка префикса DAW Lab.") from error
    require(isinstance(info, dict) and info.get("prefix") == str(prefix)
            and isinstance(info.get("dlls"), dict), "marker", "Префикс перенесён или метка повреждена.")
    require(info.get("wine") == str(loader), "wine_mismatch",
            "Префикс подготовлен другим Wine. Выберите исходный Wine или отдельный префикс.")
    for name, checksum in info["dlls"].items():
        require(name in DXVK + VKD3D, "marker", "В метке указана неизвестная библиотека.")
        dll = prefix / "drive_c/windows/system32" / (name + ".dll")
        regular(dll, "dll_changed", name)
        with dll.open("rb") as stream:
            digest = hashlib.file_digest(stream, "sha256").hexdigest()
        require(digest == checksum, "dll_changed", f"В префиксе изменилась библиотека {name}.dll.")
    return sorted(info["dlls"])


def writable(folder):
    require(folder.is_dir() and os.access(folder, os.W_OK | os.X_OK)
            and folder.stat().st_mode & 0o222, "not_writable", f"Нет доступа для записи в {folder}.")


def existing_prefix(prefix, loader, proton, prepare):
    require(prefix.is_dir() and prefix.stat().st_uid == os.getuid(), "prefix_owner",
            "Выберите собственный каталог префикса.")
    writable(prefix)
    marker = os.path.lexists(prefix / MARKER)
    require(not (marker and proton), "proton_prefix", "Для Proton нельзя использовать префикс DAW Lab.")
    require(marker or not os.path.lexists(prefix / ".dawlab"), "incomplete",
            "Подготовка этого префикса не завершена. Выберите другой каталог.")
    require(marker or not prepare, "foreign_prefix",
            "Стандартный каталог занят внешним префиксом. Выберите его явно без автоподготовки.")
    registry = prefix / "system.reg"
    regular(registry, "registry", "system.reg")
    with registry.open("rb") as stream:
        lines = stream.read(4096).splitlines()
    require(b"#arch=win64" in lines and b"#arch=win32" not in lines, "prefix_arch",
            "Нужен префикс win64 для 64-битных VST. Проверьте #arch в system.reg.")
    for name in ("drive_c/windows/system32", "dosdevices"):
        require(plain(prefix / name).is_dir(), "prefix_layout", f"В префиксе нет каталога {name}.")
    writable(prefix / "drive_c")
    link = prefix / "dosdevices/c:"
    if proton or os.path.lexists(link):
        require(link.is_symlink() and link.resolve() == prefix / "drive_c", "drive_c",
                "Диск C: должен ссылаться на drive_c выбранного префикса.")
    return managed(prefix, loader) if marker else None


def bridge(root):
    # windows_vst also accepts a split layout. launch_windows requires flat.
    folder = plain(root / "runtime/yabridge")
    lib = plain(folder / "lib") if (folder / "lib/libyabridge-vst2.so").exists() else folder
    binary = plain(folder / "bin") if (folder / "bin/yabridgectl").exists() else folder
    for kind in ("vst2", "vst3", "chainloader-vst2", "chainloader-vst3"):
        elf(lib / f"libyabridge-{kind}.so", "bridge", "yabridge", program=False)
    elf(binary / "yabridgectl", "bridge", "yabridgectl")
    elf(binary / "yabridge-host.exe.so", "bridge", "хоста yabridge", program=False)
    host = binary / "yabridge-host.exe"
    executable(host, "bridge", "хоста yabridge")
    with host.open("rb") as stream:
        header = stream.read(8192)
    require(header.startswith(b"#!") and b"WINELOADER" in header, "bridge",
            "Скрипт yabridge-host.exe не подтверждает использование WINELOADER.")
    return lib == binary == folder


def installer_environ(environ):
    """Match the editor when called from an already active Windows revision."""
    env = dict(environ)
    if env.get("DAWLAB_WINDOWS_DATA_HOME"):
        env["XDG_DATA_HOME"] = env["DAWLAB_WINDOWS_DATA_HOME"]
    return env


def effective_graphics(root, loader, names, report):
    # Load only our installed sibling. A path passed with --root cannot
    # select Python code. External Proton/Wine has its own graphics stack.
    if not names or loader != root / "runtime/wine/bin/wine":
        return
    here = Path(__file__).resolve()
    if here != root / "lib/ardour9/dawlab-compat-check":
        return
    tool = here.with_name("dawlab-graphics-check")
    try:
        regular(tool, "graphics_tool", "проверки графики")
        if tool.stat().st_mode & 0o022:
            raise ValueError("unexpected graphics helper permissions")
        checker = runpy.run_path(str(tool))["check"]
        screen = checker(root, dxvk="d3d11" in names, vkd3d="d3d12" in names)
        report["graphics"] = {key: screen[key] for key in ("code", "ok", "render_access")}
        report["warnings"].append("Vulkan · " + screen["message"])
    except (OSError, RuntimeError, ValueError, ImportError, KeyError, SyntaxError):
        report["warnings"].append("Проверка файлов Vulkan недоступна. Работа GPU не проверена.")


def named_prefix(name, data, target):
    require(isinstance(name, str) and 1 <= len(name) <= 48
            and all(c.isalpha() or c.isdecimal() or c in "_-" for c in name),
            "prefix_name", "Для имени используйте от 1 до 48 букв, цифр, дефисов или подчёркиваний.")
    expected = data / "dawlab9/windows/named" / name / "pfx"
    require(target == expected, "named_path", "Путь не соответствует имени и папке данных DAW Lab.")
    require(not os.path.lexists(expected.parent), "named_exists",
            "Имя уже занято. Выберите другое имя или укажите готовый префикс вручную.")


def diagnose(root, wine, prefix, environ, report, *, prepare_default, prepare_named=None, dxvk, vkd3d, installer, bridge_check=None):
    require(sys.platform == "linux" and os.uname().machine == "x86_64", "platform",
            "Требуется Linux x86-64.")
    root = plain(absolute(root, "установке Studio"))
    require(root.is_dir(), "root", "Не найден каталог установки Studio.")
    home = absolute(environ.get("HOME"), "домашнему каталогу")
    data = absolute(environ.get("XDG_DATA_HOME") or home / ".local/share", "каталогу данных")
    chosen = absolute(wine if wine is not None else root / "runtime/wine/bin/wine", "Wine или Proton")
    proton = chosen.name == "proton"
    report.update(root=str(root), wine=str(chosen), mode="proton" if proton else "wine",
                  script=str(chosen) if proton else None)
    require(prepare_named is None or (not prepare_default and prefix is not None and not proton),
            "prepare_conflict", "Для нового именованного префикса нужен Wine и точный путь к новому pfx.")
    require(not prepare_default or (prefix is None and not proton), "prepare_conflict",
            "Автоподготовка доступна только для стандартного префикса Wine без --prefix.")
    require(not proton or prefix is not None, "proton_prefix",
            "Укажите готовый префикс Proton, путь должен заканчиваться на pfx.")
    target = plain(absolute(prefix if prefix is not None else data / "dawlab9/windows/default/pfx",
                            "префиксу"))
    report["prefix"] = str(target)
    if prepare_named is not None:
        named_prefix(prepare_named, data, target)
    require(not target.is_relative_to(root) and not root.is_relative_to(target), "prefix_location",
            "Префикс и Studio должны находиться в разных каталогах.")
    require(not re.search(r"\$[A-Za-z_{]", str(data)), "path",
            "Путь каталога данных содержит переменную, которую Ardour может раскрыть.")
    if installer is not None:
        # The EXE is a single argv element, not a component of a search path.
        require(isinstance(installer, (str, Path)), "installer", "Укажите путь к установщику.")
        exe = Path(installer)
        require(exe.is_absolute() and str(exe).isprintable()
                and exe.suffix.lower() == ".exe" and exe.is_file(), "installer",
                "Выберите обычный локальный EXE-файл установщика.")
        with exe.open("rb") as stream:
            require(stream.read(2) == b"MZ", "installer", "У установщика отсутствует заголовок MZ.")

    install_env = {"WINEPREFIX": str(target), "WINEDEBUG": "-all"}
    host_env = dict(install_env)
    if proton:
        loader, server, version, dllpath = proton_pair(chosen, target)
        report["prefix_version"] = version
        install_env.update(STEAM_COMPAT_DATA_PATH=str(target.parent),
                           STEAM_COMPAT_CLIENT_INSTALL_PATH=environ.get("STEAM_COMPAT_CLIENT_INSTALL_PATH",
                                                                       str(home / ".steam/steam")))
        host_env["WINEDLLPATH"] = dllpath
        report["warnings"].append("Proton может обновить префикс при запуске. "
                                  "Для плагинов используйте отдельную подготовленную копию.")
    else:
        require(target.name != "pfx" or ("compatdata" not in target.parts
                and not os.path.lexists(target.parent / "version")), "proton_prefix",
                "Похоже на префикс Proton. Выберите скрипт proton из его комплекта.")
        loader, server = wine_pair(root, chosen)
        install_env.update(WINELOADER=str(chosen), WINESERVER=str(chosen.parent / "wineserver"))
    host_env.update(WINELOADER=str(loader), WINESERVER=str(server))
    report.update(loader=str(loader), server=str(server))

    present = os.path.lexists(target)
    if not present:
        require(prepare_default or prepare_named is not None, "prefix_missing",
                "Префикс отсутствует. Выберите готовый каталог или подготовку стандартного Wine.")
        require(plain(root / "runtime").is_dir(), "root", "Не найден runtime в Studio.")
        for folder in target.parents:
            require(not any(os.path.lexists(folder / n) for n in ("dosdevices", "system.reg")),
                    "prefix_location", "Нельзя создавать префикс внутри другого префикса.")
        writable(next(folder for folder in target.parents if folder.exists()))
        libraries = graphics(root, dxvk, vkd3d)
    else:
        require(prepare_named is None, "named_exists", "Именованный префикс уже существует.")
        libraries = existing_prefix(target, loader, proton, prepare_default)
        if dxvk or vkd3d:
            report["warnings"].append("В существующий префикс DXVK и vkd3d-proton не добавляются.")
    helper = root / "lib/ardour9/dawlab-windows-vst"
    if libraries is not None and bridge_check is None:
        executable(plain(helper), "helper", "помощника подготовки префикса DAW Lab")
    if libraries:
        effective_graphics(root, chosen, libraries, report)
        overrides = ",".join(libraries) + "=n"
        install_env["WINEDLLOVERRIDES"] = host_env["WINEDLLOVERRIDES"] = overrides
    report.update(managed=libraries is not None, installer={"program": str(chosen),
                  "verb": "run" if proton else None, "environment": install_env})
    report["vst"] = {"ok": False, "environment": host_env}
    try:
        if libraries is None and bridge_check is None:
            executable(plain(helper), "helper", "помощника Windows VST")
        flat = (bridge_check or bridge)(root)
    except (CompatibilityError, OSError, RuntimeError) as exc:
        # Only existing managed prefixes go through mandatory windows_vst status.
        message = f"Проверьте комплект Windows VST в Studio. {exc}"
        report["vst"].update(code="bridge", message=message)
        require(not present or libraries is None, "bridge", message)
        report["warnings"].append(message)
    else:
        if flat:
            report["vst"].update(ok=True, code="bridge_ok", message="Найдены файлы моста VST2/VST3.")
        else:
            message = "Для запуска Studio поместите файлы yabridge непосредственно в runtime/yabridge."
            report["vst"].update(code="bridge_layout", message=message)
            report["warnings"].append(message)
    return present


def check(root, wine=None, prefix=None, environ=None, *, prepare_default=False, prepare_named=None, dxvk=False,
          vkd3d=False, installer=None, bridge_check=None):
    """JSON-compatible preflight. ok also covers a permitted, still pending preparation."""
    report = {"schema": 1, "dry_run": True, "ok": False, "ready": False, "warnings": [], "limits": LIMITS}
    try:
        present = diagnose(root, wine, prefix, installer_environ(os.environ if environ is None else environ),
                           report, prepare_default=prepare_default, prepare_named=prepare_named,
                           dxvk=dxvk, vkd3d=vkd3d, installer=installer, bridge_check=bridge_check)
        pending = "prepare_named" if prepare_named is not None else "prepare_default"
        report.update(ok=True, ready=present, code="ready" if present else pending,
                      message=("Структура префикса и выбранного окружения проверена." if present else
                               "Можно подготовить именованный префикс. Он ещё не создан." if prepare_named is not None else
                               "Стандартный префикс можно подготовить. Он ещё не создан."))
    except CompatibilityError as error:
        report.update(code=error.code, message=str(error))
    except (OSError, RuntimeError, ValueError) as error:
        report.update(code="filesystem", message=f"Не удалось проверить файлы. {error}")
    return report


def require_compatible(*args, **kwargs):
    result = check(*args, **kwargs)
    if not result["ok"]:
        raise CompatibilityError(result["code"], result["message"])
    return result


class Parser(argparse.ArgumentParser):
    def error(self, message):
        raise CompatibilityError("arguments", f"Проверьте параметры. {message}")


def main(argv=None):
    parser = Parser(description="Проверка Wine или Proton и префикса без запуска", allow_abbrev=False)
    parser.add_argument("--root", help="Корень Studio, по умолчанию определяется из lib/ardour9")
    parser.add_argument("--wine", help="Абсолютный путь к Wine или скрипту proton")
    parser.add_argument("--prefix", help="Существующий каталог префикса")
    parser.add_argument("--exe", dest="installer", help="Дополнительно проверить выбранный EXE")
    parser.add_argument("--prepare-default", action="store_true", help="Проверить возможность подготовки")
    parser.add_argument("--prepare-named", help="Проверить создание нового именованного префикса Wine")
    parser.add_argument("--dxvk", action="store_true")
    parser.add_argument("--vkd3d", action="store_true")
    try:
        args = vars(parser.parse_args(argv))
        if args["root"] is None:
            here = Path(__file__).resolve().parent
            require(here.name == "ardour9" and here.parent.name == "lib", "root", "Укажите --root для Studio.")
            args["root"] = here.parent.parent
        result = check(**args)
    except CompatibilityError as error:
        result = {"schema": 1, "ok": False, "ready": False, "dry_run": True,
                  "code": error.code, "message": str(error)}
    print(json.dumps(result, ensure_ascii=False))
    return 0 if result["ok"] else 1


if __name__ == "__main__":
    sys.exit(main())
