#!/usr/bin/python3 -I
# SPDX-License-Identifier: GPL-3.0-or-later
"""Run the installer chosen in the local UI, outside the DAW environment."""
import argparse
import json
import runpy
import subprocess
import os
from pathlib import Path
import stat
import sys


class ConfigurationError(ValueError):
    pass


def absolute(path, what):
    raw = os.fspath(path)
    if not os.path.isabs(raw) or any(ord(c) < 32 for c in raw):
        raise ConfigurationError(f"Укажите абсолютный путь к {what}.")
    return Path(raw)


def executable(path):
    if not path.is_file() or not os.access(path, os.X_OK):
        raise ConfigurationError(f"Не найден исполняемый файл {path}")
    if path.stat().st_mode & (stat.S_ISUID | stat.S_ISGID):
        raise ConfigurationError("Недопустимый режим файла Wine.")
    return path


def managed_runtime(root, loader, target, create, dxvk, vkd3d, *, fresh=False):
    """Call only the bundled preparer. A failed initialization is never retried in place."""
    marker = target / ".dawlab-wine.json"
    exists = os.path.lexists(target)
    if fresh and exists:
        raise ConfigurationError("Префикс уже появился. Выберите другое имя.")
    if not exists and not create:
        return {}
    if exists and not os.path.lexists(marker):
        if create or os.path.lexists(target / ".dawlab"):
            raise ConfigurationError("Префикс не подготовлен DAW Lab. Выберите другой путь.")
        return {}
    helper = executable(root / "lib/ardour9/dawlab-windows-vst")
    command = [str(helper), "status" if exists else "prepare", "--root", str(root),
               "--prefix", str(target)]
    if loader != root / "runtime/wine/bin/wine":
        command += ["--wine", str(loader)]
    if not exists:
        if dxvk:
            command.append("--dxvk")
        if vkd3d:
            command.append("--vkd3d")
    # The preparer creates an independent HOME and XDG tree below the new prefix.
    result = subprocess.run(command, env={"PATH": "/usr/bin:/bin", "LC_ALL": "C.UTF-8"},
                            cwd=root, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                            check=False, text=True, timeout=390)
    if result.returncode:
        raise ConfigurationError("Проверьте комплект библиотек, версию Wine и соответствие префикса.")
    info = json.loads(result.stdout)
    if exists:
        info = info["checks"]["prefix"]["value"]
    allowed = {"dxgi", "d3d8", "d3d9", "d3d10core", "d3d11", "d3d12", "d3d12core"}
    if (not isinstance(info, dict) or info.get("prefix") != str(target)
            or info.get("wine") != str(loader.resolve()) or not isinstance(info.get("dlls"), dict)
            or not allowed.issuperset(info["dlls"])):
        raise ConfigurationError("Не удалось проверить подготовленный префикс.")
    return info["dlls"]


def reserve_named(root, home, data, loader, target, name, dxvk, vkd3d):
    """Repeat the UI preflight, then claim the name without reusing any existing directory."""
    if loader.name == "proton" or not name or not isinstance(name, str):
        raise ConfigurationError("Выберите Wine и имя нового префикса.")
    helper = executable(root / "lib/ardour9/dawlab-compat-check")
    command = [str(helper), "--wine", str(loader), "--prefix", str(target), "--prepare-named=" + name]
    if dxvk:
        command.append("--dxvk")
    if vkd3d:
        command.append("--vkd3d")
    result = subprocess.run(command, env={"PATH": "/usr/bin:/bin", "LC_ALL": "C.UTF-8",
                                         "HOME": str(home), "XDG_DATA_HOME": str(data)},
                            cwd=root, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                            check=False, text=True, timeout=30)
    info = json.loads(result.stdout)
    if (result.returncode or not isinstance(info, dict) or info.get("ok") is not True
            or info.get("ready") is not False or info.get("code") != "prepare_named"
            or info.get("prefix") != str(target) or info.get("wine") != str(loader)
            or info.get("root") != str(root) or info.get("managed") is not True):
        raise ConfigurationError("Не удалось подтвердить новый префикс. Проверьте окружение и имя.")
    target.parent.mkdir(mode=0o700, parents=True, exist_ok=False)


def plan(root, installer, wine, prefix, environ, *, prepare_default=False, prepare_named=None,
         dxvk=False, vkd3d=False, preflight=None, runtime_check=None):
    root = absolute(root, "установке DAW Lab")
    selected = absolute(installer, "установщику")
    if selected.suffix.lower() != ".exe" or not selected.is_file():
        raise ConfigurationError("Выберите локальный установщик Windows с расширением .exe.")
    original = selected.stat()
    with selected.open("rb") as stream:
        if stream.read(2) != b"MZ":
            raise ConfigurationError("В выбранном файле нет заголовка EXE.")
    loader = executable(absolute(wine, "Wine или Proton") if wine else root / "runtime/wine/bin/wine")
    home = absolute(environ.get("HOME", ""), "домашнему каталогу")
    if environ.get("DAWLAB_WINDOWS_DATA_HOME"):
        environ = dict(environ, XDG_DATA_HOME=environ["DAWLAB_WINDOWS_DATA_HOME"])
    data = absolute(environ.get("XDG_DATA_HOME") or home / ".local/share", "данным")
    target = absolute(prefix, "префиксу") if prefix else data / "dawlab9/windows/default/pfx"
    if prepare_default and (prefix or loader.name == "proton"):
        raise ConfigurationError("Подготовить автоматически можно только новый префикс Wine для DAW Lab.")
    if loader.name == "proton" and (target / ".dawlab-wine.json").exists():
        raise ConfigurationError("Выберите отдельный префикс Proton.")
    # The editor's separate diagnostics button is optional. Recheck the selected
    # pair after confirmation, before preparation, inside the EXE stat guard.
    if preflight is not None:
        try:
            preflight(root, wine, prefix, environ, installer=selected, prepare_default=prepare_default,
                      prepare_named=prepare_named, dxvk=dxvk, vkd3d=vkd3d)
        except ValueError as exc:
            if getattr(exc, "code", None) == "prefix_missing":
                raise ConfigurationError(f"Сначала подготовьте префикс {target}. Установщик не запущен.") from exc
            raise
    named = prepare_named is not None
    if named:
        if prepare_default or not prefix:
            raise ConfigurationError("Для именованного префикса укажите только его отдельный путь.")
        reserve_named(root, home, data, loader, target, prepare_named, dxvk, vkd3d)
    libraries = (runtime_check or managed_runtime)(root, loader, target, prepare_default or named, dxvk, vkd3d, fresh=named)
    current = selected.stat()
    if not os.path.samestat(original, current) or current.st_ctime_ns != original.st_ctime_ns:
        raise ConfigurationError("Файл изменился в процессе подготовки. Выберите установщик заново.")
    if not (target / "system.reg").is_file() or not (target / "drive_c").is_dir():
        raise ConfigurationError(f"Сначала подготовьте префикс {target}. Установщик не запущен.")
    if not target.is_dir() or target.stat().st_uid != os.getuid() or not os.access(target, os.W_OK):
        raise ConfigurationError("Префикс должен принадлежать текущему пользователю и разрешать запись.")
    # Do not let the editor's GTK, library or plugin paths leak into Wine.
    keys = ("HOME", "USER", "LOGNAME", "LANG", "LANGUAGE", "TZ", "DISPLAY", "WAYLAND_DISPLAY",
            "XAUTHORITY", "XDG_RUNTIME_DIR", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME",
            "XDG_SESSION_TYPE", "DBUS_SESSION_BUS_ADDRESS", "PULSE_SERVER", "STEAM_COMPAT_CLIENT_INSTALL_PATH")
    env = {k: v for k, v in environ.items() if k in keys or k.startswith("LC_")}
    env["PATH"] = str(loader.parent) + ":/usr/local/bin:/usr/bin:/bin"
    env["WINEPREFIX"] = str(target)
    env["WINEDEBUG"] = "-all"
    if libraries:
        env["WINEDLLOVERRIDES"] = ",".join(sorted(libraries)) + "=n"
    if loader.name == "proton":
        # A Proton prefix lives in <compatdata>/pfx. Do not silently run
        # against a different prefix or migrate an existing Wine prefix.
        if target.name != "pfx" or not (target.parent / "version").is_file():
            raise ConfigurationError("Для Proton выберите его существующий каталог compatdata/…/pfx.")
        env["STEAM_COMPAT_DATA_PATH"] = str(target.parent)
        env.setdefault("STEAM_COMPAT_CLIENT_INSTALL_PATH", str(home / ".steam/steam"))
        command = [str(loader), "run", str(selected)]
    else:
        env["WINELOADER"] = str(loader)
        if (loader.parent / "wineserver").is_file():
            env["WINESERVER"] = str(executable(loader.parent / "wineserver"))
        command = [str(loader), str(selected)]
    return command, env, selected.parent


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--exe", required=True)
    parser.add_argument("--wine")
    parser.add_argument("--prefix")
    prepare = parser.add_mutually_exclusive_group()
    prepare.add_argument("--prepare-default", action="store_true")
    prepare.add_argument("--prepare-named", help="Подготовить новый именованный префикс DAW Lab")
    parser.add_argument("--dxvk", action="store_true")
    parser.add_argument("--vkd3d", action="store_true")
    opts = parser.parse_args()
    try:
        # Installed under Studio/lib/ardour9/dawlab-installer.
        root = Path(__file__).resolve().parents[2]
        checker = Path(__file__).resolve().with_name("dawlab-compat-check")
        info = checker.lstat()
        if (not stat.S_ISREG(info.st_mode) or info.st_uid not in (0, os.getuid())
                or info.st_mode & 0o022):
            raise ConfigurationError("Проверьте права на помощник диагностики DAW Lab.")
        preflight = runpy.run_path(str(executable(checker)))["require_compatible"]
        command, env, cwd = plan(root, opts.exe, opts.wine, opts.prefix, os.environ,
                                 prepare_default=opts.prepare_default, prepare_named=opts.prepare_named,
                                 dxvk=opts.dxvk, vkd3d=opts.vkd3d, preflight=preflight)
        os.chdir(cwd)
        os.execve(command[0], command, env)
    except (OSError, ImportError, SyntaxError, RuntimeError, ValueError, KeyError, TypeError, subprocess.TimeoutExpired) as error:
        print(str(error), file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
