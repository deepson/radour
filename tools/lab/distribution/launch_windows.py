#!/usr/bin/python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Preview a Windows VST revision, exec Studio or explicitly open one new project."""
import argparse
from contextlib import ExitStack
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import stat
import subprocess
import sys


SCANS = {"vst2": ("home/.vst/yabridge", "LXVST_PATH", "DAWLAB_WINDOWS_VST2"),
         "vst3": ("home/.vst3/yabridge", "VST3_PATH", "DAWLAB_WINDOWS_VST3")}
ERRORS = (OSError, ValueError, RuntimeError, subprocess.TimeoutExpired)
SKIP = "DAWLAB_WINDOWS_RESUME_SKIP"
ORIGINAL = "DAWLAB_WINDOWS_DATA_HOME"
LIMIT = 16 * 1024 * 1024
DIGEST = re.compile("[0-9a-f]{64}")


def require(ok, message):
    if not ok:
        raise ValueError(message)


def absolute(value):
    require(isinstance(value, (str, Path)), "Нужен абсолютный путь")
    path = Path(value)
    require(path.is_absolute() and ".." not in path.parts and not str(path).startswith("//")
            and str(path).isprintable() and not set(":;").intersection(str(path)),
            f"Недопустимый путь {value!r}")
    return path


def plain(path):
    require(path.resolve(strict=True) == path, f"Ссылка в пути {path}")
    return path


def private(path):
    info = plain(path).stat()
    require(stat.S_ISDIR(info.st_mode) and info.st_uid == os.getuid()
            and not info.st_mode & 0o077, f"Нужен личный каталог 0700 {path}")


def executable(path):
    info = plain(path).stat()
    require(stat.S_ISREG(info.st_mode) and info.st_uid in (0, os.getuid())
            and not info.st_mode & (stat.S_ISUID | stat.S_ISGID | 0o022)
            and os.access(path, os.X_OK), f"Проверьте программу поставки {path}")
    return path


def unique(pairs):
    result = {}
    for key, value in pairs:
        require(key not in result, f"Повторный ключ JSON {key!r}")
        result[key] = value
    return result


def decode(raw, limit):
    require(len(raw) <= limit, "Превышен размер JSON")
    doc = json.loads(raw.decode("utf-8"), object_pairs_hook=unique)
    require(isinstance(doc, dict), "Ожидался объект JSON")
    return doc


def read(path, limit):
    info = plain(path).stat()
    require(stat.S_ISREG(info.st_mode) and info.st_uid == os.getuid()
            and not info.st_mode & 0o022, f"Проверьте владельца и режим {path}")
    with path.open("rb") as stream:
        raw = stream.read(limit + 1)
    return decode(raw, limit), hashlib.sha256(raw).hexdigest()


def storage(root, prefix, wine, data):
    # Same key as dawlab-scan-windows. It includes the requested Wine path
    # (possibly a symlink or the proton script), not the resolved ELF loader.
    key = hashlib.sha256(b"\0".join(map(os.fsencode, (root, prefix, wine)))).hexdigest()
    base = data / "dawlab9/windows/scan" / key
    for other in (prefix, root):
        require(not base.is_relative_to(other) and not other.is_relative_to(base),
                "Хранилище пересекается с установкой или префиксом")
    require(not {".vst", ".vst3", "compatdata"}.intersection(base.parts),
            "Неверный каталог ревизий")
    require(os.path.lexists(base / "current.json"),
            "Нет активной ревизии для этой установки, префикса и Wine. Проверьте dawlab-scan-windows.")
    for parent in (base, *base.parents):
        require(not any(os.path.lexists(parent / p) for p in ("dosdevices", "system.reg")),
                f"Вложение в префикс {parent}")
    private(base)
    return base


def check_routes(scan, targets):
    # status verifies chainloader bytes and the set of linked targets.
    # Preserve the scanner's additional one-to-one and format guarantees.
    remaining = set(targets)
    for kind, location in scan.items():
        for wrapper in plain(Path(location)).rglob("*.so"):
            link = (wrapper.with_suffix(".dll") if kind == "vst2" else
                    wrapper.parent.parent / "x86_64-win" / (wrapper.stem + ".vst3"))
            target = link.resolve(strict=True)
            require(link.is_symlink() and target.suffix.lower() == link.suffix
                    and str(target) in remaining, f"Неверная или повторная цель {link}")
            remaining.remove(str(target))
    require(not remaining, "Пропущены обёртки активного профиля")


def active(base, root, prefix, confirm):
    pointer, pinned = read(base / "current.json", 65536)
    folder = absolute(pointer.get("profile"))
    require(folder.parent == base and re.fullmatch("rev-[0-9a-f]{32}", folder.name),
            "Ревизия вне выбранного хранилища")
    private(folder)
    info, checksum = read(folder / "profile.json", LIMIT)
    require(confirm is None or confirm == checksum, "Активная ревизия изменилась. Повторите просмотр.")
    require(info.get("root") == str(root) and info.get("profile") == str(folder),
            "Профиль относится к другой установке или перенесён")
    env = info.get("environment")
    require(isinstance(env, dict) and env.get("WINEPREFIX") == str(prefix),
            "Указан другой Wine-префикс")
    count, targets = info.get("plugins"), info.get("targets")
    require(type(count) is int and count > 0 and isinstance(targets, list)
            and all(isinstance(t, str) for t in targets) and len(set(targets)) == len(targets) == count,
            "Неверное число плагинов")
    kinds = {Path(t).suffix.lower() for t in targets}
    require(kinds <= {".dll", ".vst3"}, "Неизвестный формат Windows VST")
    scan = {k: str(folder / SCANS[k][0]) for k, ext in (("vst2", ".dll"), ("vst3", ".vst3"))
            if ext in kinds}
    summary = {"profile": str(folder), "scan": scan, "plugins": count}
    require(type(pointer.get("schema")) is int and type(pointer.get("plugins")) is int
            and pointer == {"schema": 1, **summary, "sha256": checksum} and info.get("scan") == scan,
            "current.json не совпадает с profile.json")
    return info, summary, checksum, pinned


def status(root, prefix, wine, summary):
    helper = executable(root / "lib/ardour9/dawlab-windows-vst")
    command = [helper, "status", "--root", root, "--prefix", prefix,
               "--profile", summary["profile"]]
    if wine != root / "runtime/wine/bin/wine":
        command.extend(["--wine", wine])
    proc = subprocess.run(command, cwd=root, env={"PATH": "/usr/bin:/bin", "LC_ALL": "C.UTF-8"},
                          stdin=subprocess.DEVNULL, capture_output=True, timeout=60, check=False)
    require(proc.stdout, f"Нет ответа от dawlab-windows-vst status, код {proc.returncode}")
    result = decode(proc.stdout, LIMIT)
    checks = result.get("checks")
    require(result.get("root") == str(root) and isinstance(checks, dict),
            "Ответ status относится к другой установке")

    def checked(name):
        item = checks.get(name)
        require(isinstance(item, dict), f"Нет проверки {name}")
        require(item.get("ok") is True, str(item.get("reason", f"Ошибка проверки {name}")))
        return item.get("value")

    for name in ("platform", "wine", "yabridge", "prefix", "profile"):
        checked(name)
    require(proc.returncode == 0 and result.get("static_ok") is True
            and result.get("dry_run", True) is True and checked("profile") == summary,
            "Установленный помощник не подтвердил ревизию")
    bridge = root / "runtime/yabridge"
    require(checked("yabridge") == list(map(str, (bridge / "yabridgectl", bridge,
                                                bridge / "yabridge-host.exe"))),
            "Требуется комплект yabridge из Linux-поставки Studio")
    pair = checked("wine")
    require(isinstance(pair, list) and len(pair) == 2, "Нет пары Wine и wineserver")
    loader, server = (plain(absolute(p)) for p in pair)
    env = {"WINEPREFIX": str(prefix), "WINELOADER": str(loader), "WINESERVER": str(server)}
    if wine.name == "proton":
        proton = checked("proton")
        require(isinstance(proton, dict) and proton.get("script") == str(wine)
                and proton.get("mode") == "direct-wine" and loader.name in ("wine", "wine64")
                and isinstance(proton.get("dll_dirs"), list) and proton["dll_dirs"],
                "Не подтверждён прямой Wine из Proton")
        env["WINEDLLPATH"] = os.pathsep.join(str(plain(absolute(p))) for p in proton["dll_dirs"])
    else:
        require(loader == wine.resolve(strict=True), "Другой загрузчик Wine")
    marker = checked("prefix")
    if isinstance(marker, dict) and marker.get("dlls"):
        names = marker["dlls"]
        require(isinstance(names, dict) and names.keys() <= {
            "d3d8", "d3d9", "d3d10core", "d3d11", "dxgi", "d3d12", "d3d12core"},
            "Неизвестные переопределения DLL")
        env["WINEDLLOVERRIDES"] = ",".join(sorted(names)) + "=n"
    return env


def studio_environment(root, summary, wine_env, parent, data):
    # Keep desktop, audio and the user's Ardour configuration. Drop values
    # from other Wine/Steam sessions and application-specific loader paths.
    env = {k: v for k, v in parent.items() if not k.startswith(
        ("WINE", "PROTON", "STEAM_COMPAT_", "YABRIDGE_", "DAWLAB_", "LD_", "BASH_FUNC_"))
        and k not in ("BASH_ENV", "ENV", "BASHOPTS", "SHELLOPTS", "CDPATH", "GLOBIGNORE",
                      "GTK_PATH", "SUIL_MODULE_DIR", "VAMP_PATH", "ARDOUR_SELF",
                      "ARDOUR_DLL_PATH", "ARDOUR_CONFIG_PATH", "ARDOUR_DATA_PATH")}
    # Keep the DAW data root stable. The bundled host is first in PATH.
    bridge = root / "runtime/yabridge"
    # The qualified audio runs use quiet Wine. Keep plugin host diagnostics
    # available and let Wine choose the supported sync implementation.
    changes = {**wine_env, "WINEDEBUG": "-all", "XDG_DATA_HOME": str(data),
               ORIGINAL: str(data),
               "DAWLAB_YABRIDGE_LIBDIR": str(bridge),
               "PATH": f"{bridge}:{Path(wine_env['WINELOADER']).parent}:/usr/bin:/bin"}
    for kind, (_, key, overlay) in SCANS.items():
        managed = summary["scan"].get(kind)
        previous = parent.get(key) or (parent.get("LXVST_PLUGINS", "") if kind == "vst2" else "")
        paths = []
        if managed:
            changes[overlay] = managed
            paths.append(managed)
        for part in previous.split(os.pathsep):
            if (part and part != parent.get(overlay) and part not in paths
                    and "/dawlab9/windows/scan/" not in part):
                paths.append(part)
        env.pop(key, None)
        if paths:
            changes[key] = os.pathsep.join(paths)
    env.pop("LXVST_PLUGINS", None)
    env.update(changes)
    return env, changes


def prepare(args, parent, root, starter, resources):
    home = absolute(parent.get("HOME"))
    data = absolute(parent.get("XDG_DATA_HOME") or home / ".local/share")
    prefix = plain(absolute(args.prefix if args.prefix is not None else data / "dawlab9/windows/default/pfx"))
    wine = absolute(args.wine if args.wine is not None else root / "runtime/wine/bin/wine")
    base = storage(root, prefix, wine, data)
    fd = os.open(base, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    # Keep the read lock across validation and up to execve. The descriptor
    # is non-inheritable even when the exec replaces this process.
    resources.callback(os.close, fd)
    try:
        fcntl.flock(fd, fcntl.LOCK_SH | fcntl.LOCK_NB)
    except BlockingIOError as error:
        raise ValueError("Идёт синхронизация профиля. Повторите просмотр позже.") from error
    info, summary, checksum, pinned = active(base, root, prefix, args.confirm_sha256)
    selected = status(root, prefix, wine, summary)
    require(info["environment"] == selected,
            "Переменные Wine не соответствуют проверенному окружению")
    check_routes(summary["scan"], info["targets"])
    env, changes = studio_environment(root, summary, selected, parent, data)
    require(read(base / "current.json", 65536)[1] == pinned
            and read(Path(summary["profile"]) / "profile.json", LIMIT)[1] == checksum,
            "Ревизия изменилась во время проверки")
    reply = {"schema": 1, "ok": True, "dry_run": True, "root": str(root),
             "wine": str(wine), "prefix": str(prefix), "active_file": str(base / "current.json"),
             **summary, "sha256": checksum, "resume_fallback": True,
             "start": str(starter), "environment": changes,
             "limits": [
                 "Один Wine-префикс на весь процесс, включая другие обёртки yabridge.",
                 "HOME, настройки и кэш сохраняются. XDG_DATA_HOME указывает на каталог данных пользователя.",
                 "start.sh задаёт LD_LIBRARY_PATH из lib/ardour9. Внешние LD_* сброшены.",
                 "Без обновления PluginManager ранее сохранённые пути могут скрыть ревизию.",
                 "Запуск DAW и загрузка плагинов не проверялись.",
             ]}
    return env, reply


def execute(args, parent, *, resume=False):
    # Both programs are anchored to this installed helper. A profile, a
    # caller-selected working directory or --root cannot supply an executable.
    here = Path(__file__).resolve().parent
    root = absolute(here.parent.parent)
    require(here == root / "lib/ardour9" and (args.root is None or absolute(args.root) == root),
            "Запустите установленный помощник из lib/ardour9 выбранной Studio")
    require(not args.launch or (isinstance(args.confirm_sha256, str) and DIGEST.fullmatch(args.confirm_sha256)),
            "Без явного подтверждения SHA-256 запуск запрещён")
    starter = executable(root / "start.sh")
    project = getattr(args, "open_project", None)
    if project is not None:
        require(args.launch and not resume and not parent.get(SKIP) and not parent.get(ORIGINAL),
                "Нельзя повторно запустить профиль Windows из активного окружения")
        project = absolute(project)
        require(project.suffix == ".ardour" and project.stem == project.parent.name,
                "Нужен основной файл нового проекта .ardour")
    if resume:
        require(args.launch and args.root is None
                and not parent.get(SKIP) and not parent.get(ORIGINAL),
                "Повторный или неполный вызов автозапуска")
        absolute(args.wine)
        absolute(args.prefix)
    with ExitStack() as resources:
        try:
            env, reply = prepare(args, parent, root, starter, resources)
        except ERRORS as error:
            if not resume:
                raise
            # The remembered profile passed preview, but the revision may have
            # changed or become busy since then. Never use a partial overlay.
            warning = {"schema": 1, "ok": False, "action": "resume", "valid": False,
                       "remembered": True, "root": str(root), "error": str(error)}
            try:
                print(json.dumps(warning), file=sys.stderr, flush=True)
            except OSError:
                pass  # A closed diagnostic pipe must not block normal startup.
            env = {**parent, SKIP: "1"}
        if not args.launch:
            return reply
        if project is not None:
            # The wizard needs a definitive preflight result, even if a lock
            # or active revision changed since --status. No argv from JSON.
            info = plain(project).stat()
            require(stat.S_ISREG(info.st_mode) and info.st_uid == os.getuid() and info.st_nlink == 1
                    and os.access(project, os.R_OK), "Нужен доступный файл проекта без ссылок")
            child = subprocess.Popen([executable(starter), project], cwd=root, env=env,
                                     stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                                     stderr=subprocess.DEVNULL, start_new_session=True)
            return {"schema": 1, "ok": True, "dry_run": False, "project": str(project),
                    "sha256": reply["sha256"], "pid": child.pid}
        # Both original routes transfer control exactly once. An exec error, exit code
        # or signal from Studio is never a reason to start it again.
        os.execve(executable(starter), [str(starter)], env)


def main(argv=None):
    parser = argparse.ArgumentParser(description="Запуск одной Studio с активной ревизией Windows VST",
                                     allow_abbrev=False)
    parser.add_argument("--root", help="Сверить корень установленной Studio")
    parser.add_argument("--wine", help="Тот же Wine или скрипт proton, что при сканировании")
    parser.add_argument("--prefix", help="Тот же префикс, что при сканировании")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--dry-run", action="store_true", help="Просмотр без запуска DAW по умолчанию")
    mode.add_argument("--launch", action="store_true", help="Запустить start.sh с подтверждённой ревизией")
    mode.add_argument("--open-project", metavar="SESSION", action="append",
                      help="Открыть один новый проект .ardour с подтверждённой ревизией в отдельном процессе")
    # Private hand-off from dawlab-remember-windows. Do not select this mode
    # through inherited environment variables or modify explicit --launch.
    mode.add_argument("--resume-confirmed", action="store_true", help=argparse.SUPPRESS)
    parser.add_argument("--confirm-sha256", help="Поле sha256 из просмотра для --launch или --open-project")
    args = parser.parse_args(argv)
    if args.open_project is not None:
        if len(args.open_project) != 1:
            parser.error("Укажите один проект")
        args.open_project = args.open_project[0]
    args.launch = args.launch or args.resume_confirmed or args.open_project is not None
    if args.launch != (args.confirm_sha256 is not None) or (
            args.launch and not DIGEST.fullmatch(args.confirm_sha256)):
        parser.error("Для --launch или --open-project нужен --confirm-sha256 с 64 строчными hex-символами")
    try:
        result = execute(args, os.environ, resume=args.resume_confirmed)
    except ERRORS as error:
        print(json.dumps({"schema": 1, "ok": False, "dry_run": not args.launch, "error": str(error)}))
        return 1
    print(json.dumps(result, ensure_ascii=False, indent=2))
    return 0


if __name__ == "__main__":
    sys.exit(main())
