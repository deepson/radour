#!/usr/bin/python3 -I
# SPDX-License-Identifier: GPL-3.0-or-later
"""DAW Lab Linux x86-64. Offline inventory, new Wine prefixes and private VST wrappers."""
import argparse
from dataclasses import dataclass
import hashlib
import json
import os
from pathlib import Path
import platform
import shutil
import stat
import struct
import subprocess
import sys
import tempfile


DXVK = ("d3d8", "d3d9", "d3d10core", "d3d11", "dxgi")
VKD3D = ("d3d12", "d3d12core")
MARKER = ".dawlab-wine.json"
LIBS = tuple(f"libyabridge-{kind}.so" for kind in
             ("vst2", "vst3", "chainloader-vst2", "chainloader-vst3"))


class Problem(Exception):
    pass


def require(condition, message):
    if not condition:
        raise Problem(message)


def absolute(value):
    path = Path(value)
    if not path.is_absolute() or ".." in path.parts or ":" in value or not value.isprintable():
        raise argparse.ArgumentTypeError("Нужен абсолютный путь без '..', двоеточий и управляющих символов")
    return path


def plain(path):
    require(path.resolve() == path, f"Путь содержит символическую ссылку: {path}")
    return path


def regular(path):
    require(path.is_file() and not path.is_symlink(), f"Нужен обычный файл без ссылок: {path}")


def elf(path, executable=False):
    regular(path)
    with path.open("rb") as stream:
        head = stream.read(64)
        size = os.fstat(stream.fileno()).st_size
    require(len(head) == 64 and head[:6] == b"\x7fELF\x02\x01" and head[18:20] == b"\x3e\x00",
            f"Требуется Linux ELF x86-64: {path}")
    kind = struct.unpack_from("<H", head, 16)[0]
    offset = struct.unpack_from("<Q", head, 32)[0]
    header_size, entry_size, count = struct.unpack_from("<HHH", head, 52)
    require(kind in (2, 3) and header_size == 64 and entry_size == 56 and count > 0
            and offset >= header_size and offset + entry_size * count <= size,
            f"Некорректная таблица программных заголовков ELF: {path}")
    if executable:
        require(os.access(path, os.X_OK), f"Нет права на запуск: {path}")
        require(not path.stat().st_mode & (stat.S_ISUID | stat.S_ISGID),
                f"Недопустимый режим исполняемого файла: {path}")
    return path


def pe64(path):
    regular(path)
    with path.open("rb") as stream:
        dos = stream.read(64)
        require(len(dos) == 64 and dos[:2] == b"MZ", f"Нет заголовка MZ: {path}")
        stream.seek(int.from_bytes(dos[60:64], "little"))
        head = stream.read(26)
    require(len(head) == 26 and head[:6] == b"PE\0\0\x64\x86"
            and head[24:] == b"\x0b\x02" and struct.unpack_from("<H", head, 22)[0] & 0x2000,
            f"Нужна DLL PE32+ x86-64: {path}")
    return path


def digest(path):
    regular(path)
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def write_new(path, info):
    with path.open("x", encoding="utf-8") as stream:
        json.dump(info, stream, ensure_ascii=False, indent=2)
        stream.write("\n")


def wine_pair(args):
    chosen = args.wine or args.root / "runtime/wine/bin/wine"
    # Allow a Wine distribution's own loader symlink, never a PATH fallback.
    loader = chosen.resolve(strict=True)
    server = (chosen.parent / "wineserver").resolve(strict=True)
    if not args.wine:
        bundle = args.root / "runtime/wine"
        require(loader.is_relative_to(bundle) and server.is_relative_to(bundle),
                "Ссылка Wine выходит за пределы комплекта")
    return elf(loader, True), elf(server, True)


@dataclass(frozen=True)
class Runtime:
    loader: Path
    server: Path
    proton: dict | None = None

    def environment(self, prefix, libraries):
        env = wine_env(prefix, self.loader, self.server, libraries)
        if self.proton:
            env["WINEDLLPATH"] = os.pathsep.join(self.proton["dll_dirs"])
        return env


def proton_runtime(args):
    """Recognize a prepared layout, never execute the launcher or migrate pfx."""
    script = plain(args.proton)
    regular(script)
    require(script.name == "proton" and os.access(script, os.X_OK)
            and not script.stat().st_mode & (stat.S_ISUID | stat.S_ISGID),
            f"Нужен исполняемый скрипт proton: {script}")
    with script.open("rb") as stream:
        header = stream.read(1024 * 1024)
    require(header.startswith(b"#!") and b"STEAM_COMPAT_DATA_PATH" in header,
            f"Не распознан скрипт proton: {script}")
    require(args.prefix and args.prefix.name == "pfx",
            "Нужен --prefix /путь/к/compatdata/…/pfx, уже подготовленный Proton")
    prefix = plain(args.prefix)
    compat = prefix.parent
    require(not compat.is_relative_to(script.parent) and not script.parent.is_relative_to(compat),
            "Каталоги compatdata и Proton должны быть раздельными")
    version = compat / "version"
    regular(version)
    require(0 < version.stat().st_size <= 4096, f"Неверный размер {version}")
    revision = version.read_text(encoding="utf-8").strip()
    require(revision and revision.isprintable(), f"Не распознана версия префикса: {version}")
    require(prefix_check(prefix) is None, "Префикс DAW Lab нельзя подменять префиксом Proton")
    drive = prefix / "dosdevices/c:"
    require(drive.is_symlink() and drive.resolve(strict=True) == prefix / "drive_c",
            f"Неверная привязка диска C: {drive}")

    # 'dist' is the older layout. If 'files' exists, never fall back to
    # a possibly stale second installation when validation fails.
    bundle = script.parent / "files"
    if not os.path.lexists(bundle):
        bundle = script.parent / "dist"
    binary = plain(bundle / "bin")
    require(binary.is_dir(), f"Нет files/bin или dist/bin рядом с {script}")
    chosen = args.loader
    if chosen is None:
        chosen = binary / "wine64"
        if not os.path.lexists(chosen):
            chosen = binary / "wine"
    require(chosen.parent == binary and chosen.name in ("wine", "wine64"),
            f"Загрузчик должен быть wine или wine64 из {binary}")

    def executable(path, names):
        resolved = path.resolve(strict=True)
        require(resolved.parent == binary and resolved.name in names,
                f"Недопустимая цель ссылки: {path} → {resolved}")
        return elf(resolved, True)

    loader = executable(chosen, ("wine", "wine64"))
    server = executable(binary / "wineserver", ("wineserver", "wineserver64"))
    dll_dirs = []
    for name in ("lib64/wine", "lib/wine"):
        folder = bundle / name
        if folder.is_dir():
            target = folder.resolve(strict=True)
            require(target.is_relative_to(bundle) and os.pathsep not in str(target)
                    and str(target).isprintable(), f"Недопустимый каталог библиотек Wine: {folder}")
            if str(target) not in dll_dirs:
                dll_dirs.append(str(target))
    require(dll_dirs, f"Не найден каталог библиотек Wine в {bundle}")
    ntdll = next((Path(folder) / name for folder in dll_dirs
                  for name in ("x86_64-unix/ntdll.so", "ntdll.dll.so", "ntdll.so")
                  if (Path(folder) / name).is_file()), None)
    require(ntdll, f"Не найдена 64-битная Unix-библиотека ntdll в {bundle}")
    ntdll = ntdll.resolve(strict=True)
    require(ntdll.is_relative_to(bundle) and ntdll.name in ("ntdll.so", "ntdll.dll.so"),
            "Неверная ссылка на библиотеку ntdll комплекта Proton")
    elf(ntdll)
    return Runtime(loader, server, {
        "script": str(script), "distribution": str(bundle), "compatdata": str(compat),
        "prefix_version": revision, "dll_dirs": dll_dirs,
        "sha256": {p.name: digest(p) for p in (script, loader, server, ntdll)},
        "mode": "direct-wine",
        "warning": "Используется Wine из комплекта. Запуск через Steam Runtime и совместимость с pfx не проверялись.",
    })


def runtime(args):
    if args.proton:
        require(args.command != "prepare",
                "Proton: создание и обновление префикса запрещены. Используйте status или sync с готовым pfx.")
        try:
            return proton_runtime(args)
        except (Problem, OSError, ValueError, RuntimeError) as err:
            raise Problem(f"Проверка Proton не пройдена: {err}") from err
    require(not args.loader, "--loader применим только вместе со скриптом proton")
    if args.prefix and args.prefix.name == "pfx":
        require("compatdata" not in args.prefix.parts
                and not os.path.lexists(args.prefix.parent / "version"),
                "Похоже на compatdata Proton. Явно укажите --proton /путь/к/proton и готовый pfx.")
    return Runtime(*wine_pair(args))


def bridge_files(root):
    bridge = plain(root / "runtime/yabridge")
    lib = bridge / "lib" if (bridge / "lib" / LIBS[0]).exists() else bridge
    binary = bridge / "bin" if (bridge / "bin/yabridgectl").exists() else bridge
    ctl = elf(plain(binary / "yabridgectl"), True)
    for name in LIBS:
        elf(plain(lib / name))
    host = plain(binary / "yabridge-host.exe")
    regular(host)
    with host.open("rb") as stream:
        header = stream.read(8192)
    require(os.access(host, os.X_OK) and header.startswith(b"#!") and b"WINELOADER" in header,
            f"Нет подтверждённого скрипта хоста с WINELOADER: {host}")
    elf(binary / "yabridge-host.exe.so")
    return ctl, lib, host


def dlls(root, dxvk, vkd3d):
    paths = {}
    groups = [
        ("dxvk", DXVK if dxvk else (("dxgi",) if vkd3d else ())),
        ("vkd3d-proton", VKD3D if vkd3d else ()),
    ]
    for folder, names in groups:
        if not names:
            continue
        base = root / "runtime" / folder
        directory = plain(base / "x64" if (base / "x64").is_dir() else base)
        for name in names:
            paths[name] = pe64(directory / f"{name}.dll")
    return paths


def prefix_check(prefix, *, initializing=False):
    plain(prefix)
    require(prefix.is_dir(), f"Префикс не найден: {prefix}")
    require(prefix.stat().st_uid == os.getuid(), f"Префикс принадлежит другому пользователю: {prefix}")
    reg = prefix / "system.reg"
    regular(reg)
    with reg.open("rb") as stream:
        require(b"#arch=win64" in stream.read(4096).splitlines(),
                f"Не подтверждён 64-битный префикс: {prefix}")
    for name in ("drive_c/windows/system32", "dosdevices"):
        require(plain(prefix / name).is_dir(), f"Нет каталога {name} в {prefix}")
    marker = prefix / MARKER
    if not os.path.lexists(marker):
        require(initializing or not os.path.lexists(prefix / ".dawlab"),
                "Префикс не был подготовлен до конца")
        return None
    regular(marker)
    require(marker.stat().st_size <= 32768, f"Слишком большой файл профиля: {marker}")
    data = json.loads(marker.read_text(encoding="utf-8"))
    require(isinstance(data, dict) and data.get("prefix") == str(prefix)
            and isinstance(data.get("dlls"), dict), f"Неверный профиль {marker}")
    for name, checksum in data["dlls"].items():
        require(name in DXVK + VKD3D, "Неизвестная библиотека в профиле")
        path = prefix / "drive_c/windows/system32" / (name + ".dll")
        require(digest(path) == checksum, f"Изменилась DLL в префиксе: {path}")
    return data


def platform_check():
    require(sys.platform == "linux" and platform.machine() == "x86_64",
            "Поддерживается только Linux x86-64")
    return "Linux x86-64"


def status(args):
    # This entire command is read-only. Report the other checks even when
    # the selected runtime cannot be validated.
    selected = None
    try:
        selected = runtime(args)
        wine = {"ok": True, "value": [str(selected.loader), str(selected.server)]}
    except (Problem, OSError, ValueError, RuntimeError) as err:
        wine = {"ok": False, "reason": str(err)}
    report = {"root": str(args.root), "static_ok": wine["ok"], "dry_run": True,
              "checks": {"wine": wine},
              "limits": "Только файлы и архитектура. Wine, плагины, Vulkan и совместимость версий не проверялись."}
    if args.proton:
        report["checks"]["proton"] = ({"ok": True, "value": selected.proton}
                                      if selected else wine.copy())
    checks = [
        ("platform", platform_check, True),
        ("yabridge", lambda: list(map(str, bridge_files(args.root))), True),
        ("dxvk", lambda: list(dlls(args.root, True, False)), args.dxvk),
        ("vkd3d-proton", lambda: list(dlls(args.root, False, True)), args.vkd3d),
    ]
    if args.prefix:
        def inspect():
            meta = prefix_check(args.prefix)
            if meta:
                require(selected and meta.get("wine") == str(selected.loader),
                        f"Для этого префикса выбран другой Wine: {meta.get('wine')}")
            return meta or "Внешний win64, доступ только для чтения"
        checks.append(("prefix", inspect, True))
    if args.profile:
        checks.append(("profile", lambda: inspect_profile(args, selected), True))
    for name, check, required in checks:
        try:
            result = {"ok": True, "value": check()}
        except (Problem, OSError, ValueError, RuntimeError) as err:
            result = {"ok": False, "reason": str(err)}
            if required:
                report["static_ok"] = False
        report["checks"][name] = result
    return report


def isolated(directory):
    env = {"LANG": "C.UTF-8", "LC_ALL": "C.UTF-8", "RAYON_NUM_THREADS": "1"}
    for var, name in (("HOME", "home"), ("XDG_CONFIG_HOME", "config"),
                      ("XDG_CACHE_HOME", "cache"), ("XDG_DATA_HOME", "data"),
                      ("XDG_STATE_HOME", "state"), ("XDG_RUNTIME_DIR", "run"),
                      ("TMPDIR", "tmp"), ("PATH", "empty-bin")):
        path = directory / name
        path.mkdir(mode=0o700)
        env[var] = str(path)
    return env


def run(argv, env, cwd):
    proc = subprocess.run(argv, env=env, cwd=cwd, stdin=subprocess.DEVNULL,
                          stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                          timeout=180, encoding="utf-8", errors="replace", check=False)
    require(proc.returncode == 0,
            f"{argv[0]} завершился с кодом {proc.returncode}: {proc.stdout[-2000:]}")
    return proc.stdout


def wine_env(prefix, loader, server, libraries):
    env = {"WINEPREFIX": str(prefix), "WINELOADER": str(loader), "WINESERVER": str(server)}
    if libraries:
        env["WINEDLLOVERRIDES"] = ",".join(sorted(libraries)) + "=n"
    return env


def prepare(args, selected):
    prefix = plain(args.prefix)
    require(not os.path.lexists(prefix), f"Путь уже существует, выбранный префикс не изменён: {prefix}")
    loader, server = selected.loader, selected.server
    libraries = dlls(args.root, args.dxvk, args.vkd3d)
    hashes = {name: digest(path) for name, path in libraries.items()}
    if args.dry_run:
        return {"dry_run": True, "prefix": str(prefix), "dlls": hashes,
                "environment": selected.environment(prefix, libraries),
                "commands": [[str(loader), "wineboot.exe", "-i"], [str(server), "-w"]]}
    # A failed initialization is never retried in place. Never replace a
    # system32 file, including Wine's own builtins in an existing prefix.
    prefix.mkdir(mode=0o700, parents=True)
    try:
        private = prefix / ".dawlab"
        private.mkdir(mode=0o700)
        env = isolated(private)
        launch = selected.environment(prefix, libraries)
        env.update(launch)
        env.update(WINEARCH="win64", PATH=f"{loader.parent}:/usr/bin:/bin",
                   WINEDLLOVERRIDES="mscoree,mshtml=;winemenubuilder.exe=")
        if libraries:
            system = prefix / "drive_c/windows/system32"
            system.mkdir(parents=True)
            for name, source in libraries.items():
                with source.open("rb") as src, (system / f"{name}.dll").open("xb") as dst:
                    shutil.copyfileobj(src, dst)
            env["WINEDLLOVERRIDES"] += ";" + launch["WINEDLLOVERRIDES"]
        run([loader, "wineboot.exe", "-i"], env, private)
        run([server, "-w"], env, private)
        prefix_check(prefix, initializing=True)
        for name, checksum in hashes.items():
            require(digest(system / f"{name}.dll") == checksum,
                    f"Wine изменил {name}.dll при инициализации")
        record = {"prefix": str(prefix), "wine": str(loader), "dlls": hashes}
        write_new(prefix / MARKER, record)
        return {**record, "environment": launch,
                "note": "Примените environment при запуске хоста. Для DLL используются переменные окружения."}
    except (OSError, ValueError, Problem, subprocess.TimeoutExpired) as err:
        raise Problem(f"Подготовка не завершена. Оставлен новый каталог {prefix}. "
                      f"Для повтора укажите другой путь. {err}") from err


def sources(args):
    """Do not let yabridgectl recurse through links, other prefixes or CLAP."""
    drive = args.prefix / "drive_c"
    roots = {}
    for kind, folders in (("vst2", args.vst2), ("vst3", args.vst3)):
        for path in folders:
            plain(path)
            require(path.is_dir() and drive in path.parents,
                    f"Укажите каталог плагинов внутри {drive}: {path}")
            require(path.relative_to(drive).parts[0].lower() != "windows",
                    "Системный каталог Windows нельзя сканировать как VST")
            for ancestor in path.parents:
                if ancestor == args.prefix:
                    break
                require(not os.path.lexists(ancestor / "dosdevices"), "Обнаружен вложенный префикс")
            require(not any(p in path.parents or path in p.parents for p in roots),
                    "Пересекающиеся каталоги плагинов")
            roots.setdefault(path, set()).add(kind)
    require(roots, "Укажите хотя бы один каталог --vst2 или --vst3")
    candidates = {}

    def onerror(err):
        raise err

    for folder, kinds in roots.items():
        for parent, directories, files in os.walk(folder, onerror=onerror):
            for name in directories + files:
                path = Path(parent) / name
                require(not path.is_symlink() and (path.is_dir() or path.is_file()),
                        f"Недопустимая ссылка или специальный файл: {path}")
                require(name.lower() != "dosdevices" and path.suffix.lower() != ".clap",
                        f"Посторонний формат или вложенный префикс: {path}")
            for name in files:
                path = Path(parent) / name
                kind = {".dll": "vst2", ".vst3": "vst3"}.get(path.suffix.lower())
                if not kind:
                    continue
                require(kind in kinds, f"Нужен явный параметр --{kind} для смешанного каталога {folder}")
                pe64(path)
                key = (kind, path.relative_to(folder).as_posix().casefold())
                require(key not in candidates, f"Конфликт имён плагинов: {path}")
                candidates[key] = path
    require(candidates, "В выбранных каталогах нет DLL VST2/VST3 x86-64")
    return roots, candidates


def verify_outputs(home, lib, candidates):
    scan = {}
    targets = set()
    for kind, base in (("vst2", ".vst"), ("vst3", ".vst3")):
        folder = home / base / "yabridge"
        if not folder.exists():
            continue
        plain(folder)
        expected = digest(lib / f"libyabridge-chainloader-{kind}.so")
        for wrapper in folder.rglob("*.so"):
            require(not wrapper.is_symlink() and digest(wrapper) == expected,
                    f"Неверная обёртка: {wrapper}")
            if kind == "vst2":
                link = wrapper.with_suffix(".dll")
            else:
                link = wrapper.parent.parent / "x86_64-win" / (wrapper.stem + ".vst3")
            require(link.is_symlink(), f"Нет ссылки на Windows-плагин: {link}")
            targets.add(link.resolve(strict=True))
            scan[kind] = str(folder)
    missing = candidates - targets
    unknown = targets - candidates
    require(not missing and not unknown,
            f"Неполный результат yabridgectl. Пропущено {len(missing)}, лишних {len(unknown)}. "
            f"Проверьте экспорт плагинов и вспомогательные DLL: {sorted(map(str, missing | unknown))[:5]}")
    return scan


def bridge_sources(lib, host):
    return [lib / name for name in LIBS] + [host, host.with_suffix(".exe.so")]


def runtime_pins(root, selected, lib, host):
    # Derive paths from the validated runtime. Never open a path from
    # a digest map in profile.json. Leave Windows plugin identity to DAW.
    files = {"wine": selected.loader, "wineserver": selected.server}
    files.update({"yabridge/" + path.name: path for path in bridge_sources(lib, host)})
    # A release may also replace supporting libraries. Pin the packaged
    # inventory when present, without treating it as proof of file integrity.
    manifest = root / "share/dawlab/runtime.json"
    if os.path.lexists(manifest):
        files["inventory"] = plain(manifest)
    bundle = root / "runtime/wine"
    if selected.loader.is_relative_to(bundle):
        # Account for the three lib layouts supported by bundle_wine.py.
        for base in ("lib/wine", "lib64/wine", "lib/x86_64-linux-gnu/wine"):
            for name in ("x86_64-unix/ntdll.so", "x86_64-unix/wine", "x86_64-windows/ntdll.dll"):
                path = bundle / base / name
                if os.path.lexists(path):
                    files[base + "/" + name] = plain(path)
    return {key: digest(path) for key, path in files.items()}


def inspect_profile(args, selected):
    require(selected, "Сначала устраните ошибку проверки загрузчика")
    require(args.prefix, "Для проверки профиля укажите --prefix")
    folder = plain(args.profile)
    path = folder / "profile.json"
    regular(path)
    require(path.stat().st_size <= 16 * 1024 * 1024, "Слишком большой файл профиля")
    info = json.loads(path.read_text(encoding="utf-8"))
    require(isinstance(info, dict) and isinstance(info.get("environment"), dict)
            and info["environment"].get("WINEPREFIX") == str(args.prefix),
            "Профиль относится к другому префиксу или повреждён")
    require(info.get("root") == str(args.root) and info.get("profile") == str(folder)
            and info.get("proton") == selected.proton,
            "Изменилась установка, версия префикса или комплект Proton. Проверьте прежний профиль.")
    meta = prefix_check(args.prefix)
    expected = selected.environment(args.prefix, meta["dlls"] if meta else {})
    require(info["environment"] == expected, "Окружение профиля не соответствует выбранному Wine")
    paths = info.get("targets")
    require(isinstance(paths, list) and paths and all(isinstance(p, str) for p in paths),
            "Нет списка подключённых плагинов")
    targets = set()
    for name in paths:
        plugin = Path(name)
        require(args.prefix / "drive_c" in plugin.parents and ".." not in plugin.parts,
                "Цель вне указанного префикса")
        targets.add(pe64(plain(plugin)))
    _, lib, host = bridge_files(args.root)
    require(info.get("prepend_path") == [str(host.parent), str(selected.loader.parent)],
            "Пути поиска хоста и Wine в профиле изменились")
    for var, name in (("XDG_CONFIG_HOME", "config"), ("XDG_DATA_HOME", "data")):
        path = plain(folder / name)
        require(info.get(var) == str(path) and path.is_dir(), f"Повреждён путь профиля {var}")
    bridge = plain(folder / "data/yabridge")
    for source in bridge_sources(lib, host):
        link = bridge / source.name
        require(link.is_symlink() and link.resolve(strict=True) == source,
                f"Изменилась ссылка yabridge в профиле: {link}")
    require(info.get("runtime_files_sha256") == runtime_pins(args.root, selected, lib, host),
            "Комплект Wine или yabridge изменился либо ревизия создана без контрольных сумм. "
            "Проверьте выбранный Wine, повторите синхронизацию и подтвердите новую ревизию.")
    scan = verify_outputs(folder / "home", lib, targets)
    require(info.get("scan") == scan and len(targets) == info.get("plugins"),
            "Список обёрток не соответствует профилю")
    return {"scan": scan, "plugins": len(targets), "profile": str(folder)}


def sync(args, selected):
    loader = selected.loader
    ctl, lib, host = bridge_files(args.root)
    meta = prefix_check(args.prefix)
    if meta:
        require(meta.get("wine") == str(loader),
                f"Для префикса нужен --wine {meta.get('wine')}. После переноса укажите прежний "
                "доступный Wine или подготовьте другой префикс. Не переносите старую ревизию.")
    if selected.proton:
        require(args.profile, "Proton: задайте новый --profile вне compatdata и установки Proton")
        require(args.profile.parent.is_dir(), f"Нет родительского каталога профиля: {args.profile.parent}")
        require("compatdata" not in args.profile.parts,
                "Профиль yabridge должен быть за пределами compatdata")
        for protected in (args.prefix.parent, args.proton.parent):
            require(not args.profile.is_relative_to(protected),
                    f"Proton: нельзя записывать профиль в {protected}")
    if args.profile:
        directory = plain(args.profile)
        outside_prefixes(directory)
        require(not directory.is_relative_to(args.prefix) and not directory.is_relative_to(args.root),
                "Профиль должен быть вне префикса и установки")
        require(not os.path.lexists(directory), f"Профиль уже существует: {directory}")
    roots, candidates = sources(args)
    launch = selected.environment(args.prefix, meta["dlls"] if meta else {})
    plan = {
        "root": str(args.root), "environment": launch,
        "prepend_path": [str(host.parent), str(loader.parent)],
        "sources": [str(p) for p in roots],
        "targets": sorted(map(str, candidates.values())),
    }
    if selected.proton:
        plan["proton"] = selected.proton
    if args.dry_run:
        return {**plan, "dry_run": True, "profile": str(args.profile) if args.profile else None,
                "limits": "Проверены только входные файлы. Обёртки не создавались."}
    plan["runtime_files_sha256"] = runtime_pins(args.root, selected, lib, host)
    if args.profile:
        directory.mkdir(mode=0o700, parents=not selected.proton)
    else:
        directory = Path(tempfile.mkdtemp(prefix=".dawlab-yabridge-", dir=args.prefix.parent))
    created = directory.stat()
    try:
        env = isolated(directory)
        config = Path(env["XDG_CONFIG_HOME"]) / "yabridgectl"
        config.mkdir()
        # yabridgectl 5.1.1 on this Linux build panics on 'set --path'.
        # Seed the documented centralized layout in the new profile only.
        with (config / "config.toml").open("x", encoding="utf-8") as stream:
            stream.write(f"yabridge_home = {json.dumps(str(lib), ensure_ascii=False)}\n"
                         'plugin_dirs = []\nvst2_location = "centralized"\n'
                         'no_verify = true\nblacklist = []\n')
        bridge = Path(env["XDG_DATA_HOME"]) / "yabridge"
        bridge.mkdir()
        for source in bridge_sources(lib, host):
            (bridge / source.name).symlink_to(source)
        for folder in roots:
            run([ctl, "add", folder], env, directory)
        # Confirm this controller understood our private configuration. In
        # particular, refuse inline mode before anything can touch a source.
        import tomllib
        with (config / "config.toml").open("rb") as stream:
            settings = tomllib.load(stream)
        require(settings.get("vst2_location") == "centralized"
                and settings.get("no_verify") is True
                and settings.get("yabridge_home") == str(lib)
                and isinstance(settings.get("plugin_dirs"), list)
                and all(isinstance(d, str) for d in settings["plugin_dirs"])
                and sorted(settings["plugin_dirs"]) == sorted(map(str, roots)),
                "yabridgectl не подтвердил изоляцию и выбранные каталоги")
        # PATH deliberately contains no Wine, winedump or host. The tested
        # yabridgectl uses its own PE parser. Never use --prune or --force.
        log = run([ctl, "sync", "--no-verify"], env, directory)
        targets = set(candidates.values())
        scan = verify_outputs(Path(env["HOME"]), lib, targets)
        require(runtime(args) == selected and bridge_files(args.root) == (ctl, lib, host)
                and runtime_pins(args.root, selected, lib, host) == plan["runtime_files_sha256"],
                "Комплект Wine, Proton или yabridge изменился во время синхронизации")
        result = {
            **plan, "profile": str(directory), "scan": scan, "plugins": len(targets),
            "XDG_DATA_HOME": env["XDG_DATA_HOME"], "XDG_CONFIG_HOME": env["XDG_CONFIG_HOME"],
            "report": log[-1500:],
            "limits": "Обёртки созданы, загрузка Windows-плагинов не проверялась.",
        }
        write_new(directory / "profile.json", result)
        return result
    except (OSError, ValueError, Problem, RuntimeError, subprocess.TimeoutExpired) as err:
        if selected.proton:
            # Only the directory made by this invocation. Never follow
            # wrapper links to Windows plugins when discarding a failed run.
            if (shutil.rmtree.avoids_symlink_attacks and directory.exists()
                    and directory.resolve() == directory
                    and os.path.samestat(directory.lstat(), created)):
                shutil.rmtree(directory)
                raise Problem(f"Создание профиля Proton отменено: {err}") from err
        raise Problem(f"Не используйте незавершённый профиль {directory}. {err}") from err


def outside_prefixes(path):
    for parent in path.parents:
        require(not any(os.path.lexists(parent / file) for file in ("dosdevices", "system.reg")),
                f"Нельзя создавать вложенный профиль или префикс в {parent}")


def main(argv=None):
    cli = argparse.ArgumentParser(description="DAW Lab · Windows VST для Linux x86-64")
    commands = cli.add_subparsers(dest="command", required=True)
    for name, info in (("status", "Проверить файлы без запуска Wine"),
                       ("prepare", "Создать новый префикс. Запускает выбранный Wine"),
                       ("sync", "Создать отдельный профиль yabridge без запуска Wine")):
        parser = commands.add_parser(name, help=info, description=info, allow_abbrev=False)
        parser.add_argument("--root", required=True, type=absolute, help="Корень Studio")
        parser.add_argument("--wine", type=absolute, help="Бинарник Wine или явный путь к скрипту proton")
        parser.add_argument("--proton", type=absolute, help="Скрипт proton готового комплекта, без запуска")
        parser.add_argument("--loader", "--proton-loader", type=absolute,
                            help="Абсолютный путь к wine64 или wine внутри выбранного Proton")
        parser.add_argument("--dry-run", action="store_true",
                            help="Проверить план без записи и запуска программ. Для status включено всегда")
        parser.add_argument("--prefix", type=absolute, required=name != "status",
                            help="Абсолютный путь общего или индивидуального префикса")
        if name == "status":
            parser.add_argument("--profile", type=absolute, help="Проверить созданные обёртки с --prefix")
        if name != "sync":
            parser.add_argument("--dxvk", action="store_true", help="DXVK x64 из комплекта")
            parser.add_argument("--vkd3d", action="store_true",
                                help="vkd3d-proton x64 и dxgi.dll из DXVK")
        else:
            parser.add_argument("--profile", type=absolute, help="Новый каталог для HOME и XDG")
            for kind in ("vst2", "vst3"):
                parser.add_argument("--" + kind, action="append", default=[], type=absolute,
                                    help="Каталог внутри drive_c, можно повторять")
    args = cli.parse_args(argv)
    try:
        require(sys.version_info >= (3, 11), "Требуется Python 3.11 или новее")
        plain(args.root)
        # Match the installer's --wine /path/to/proton spelling. A separate
        # --proton can also be paired with an explicit bundled Wine binary.
        if args.wine and args.wine.name == "proton":
            require(not args.proton, "Укажите скрипт proton один раз")
            args.proton, args.wine = args.wine, None
        if args.proton and args.wine:
            require(not args.loader, "Выберите один загрузчик Wine для Proton")
            args.loader, args.wine = args.wine, None
        if args.command == "status":
            result = status(args)
        else:
            platform_check()
            require(args.root.is_dir() and plain(args.root / "runtime").is_dir(),
                    f"Нет каталога runtime в Studio: {args.root}")
            require(not args.prefix.is_relative_to(args.root), "Префикс должен быть вне установки")
            outside_prefixes(args.prefix)
            selected = runtime(args)
            result = prepare(args, selected) if args.command == "prepare" else sync(args, selected)
        print(json.dumps(result, ensure_ascii=False, indent=2))
        return 0 if result.get("static_ok", True) else 1
    except (Problem, OSError, ValueError, RuntimeError, subprocess.TimeoutExpired) as err:
        print(f"Windows VST: {err}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
