#!/usr/bin/python3 -I
# SPDX-License-Identifier: GPL-3.0-or-later
"""Discover installed Windows VSTs. Only --sync builds and activates a private profile."""
import argparse
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import stat
import subprocess
import sys
import tempfile
import uuid


# Only fixed locations below drive_c. In particular do not recurse into
# users, Windows or Program Files as a whole, or the 32-bit program tree.
LOCATIONS = {
    "vst2": ("Program Files/VstPlugins", "Program Files/Steinberg/VstPlugins",
             "Program Files/Common Files/VST2", "Program Files/Common Files/VstPlugins",
             "Program Files/Cakewalk/Vstplugins", "Program Files/VST2", "VstPlugins", "VST2"),
    "vst3": ("Program Files/Common Files/VST3", "Program Files/VST3", "VST3"),
}
FORMATS = {".dll": "vst2", ".vst3": "vst3"}
PRIVATE = {"vst2": "home/.vst/yabridge", "vst3": "home/.vst3/yabridge"}
LIMIT = 16 * 1024 * 1024


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def absolute(value):
    path = Path(value)
    require(path.is_absolute() and ".." not in path.parts and not str(path).startswith("//")
            and ":" not in str(path) and str(path).isprintable(), f"Недопустимый путь {path!s}")
    return path


def plain(path):
    require(path.resolve() == path, f"Символическая ссылка в пути {path}")
    return path


def location(drive, relative):
    # Windows installers differ in the case of VstPlugins etc. Never pick
    # an arbitrary winner when two Unix directories have the same folded name.
    folder = drive
    for part in relative.split("/"):
        matches = [p for p in folder.iterdir() if p.name.casefold() == part.casefold()]
        if not matches:
            return None
        require(len(matches) == 1, f"Неоднозначное имя {part} в {folder}")
        folder = matches[0]
        require(not folder.is_symlink() and folder.is_dir(), f"Нужен обычный каталог {folder}")
    return folder


def fail_walk(error):
    raise error


def discover(prefix):
    sources = {kind: [] for kind in LOCATIONS}
    targets = {}
    if not os.path.lexists(prefix):
        return sources, targets
    drive = plain(prefix / "drive_c")
    require(drive.is_dir() and prefix.stat().st_uid == os.getuid(), f"Проверьте префикс {prefix}")
    for kind, choices in LOCATIONS.items():
        for relative in choices:
            folder = location(drive, relative)
            if folder is None:
                continue
            before = len(targets)
            for parent, dirs, files in os.walk(folder, onerror=fail_walk):
                for name in dirs + files:
                    path = Path(parent) / name
                    require(not path.is_symlink() and (path.is_dir() or path.is_file())
                            and name.casefold() != "dosdevices", f"Недопустимый объект {path}")
                for name in files:
                    path = Path(parent) / name
                    fmt = FORMATS.get(path.suffix.lower())
                    if fmt:
                        require(fmt == kind, f"Смешанные форматы в {folder}")
                        targets[str(path)] = kind
            if len(targets) > before:
                sources[kind].append(str(folder))
    return sources, targets


def storage(data, root, prefix, wine):
    # Each installation, prefix and requested runtime has its own pointer.
    key = hashlib.sha256(os.fsencode(root) + b"\0" + os.fsencode(prefix)
                         + b"\0" + os.fsencode(wine)).hexdigest()
    base = plain(data / "dawlab9/windows/scan" / key)
    require(not base.is_relative_to(root) and not base.is_relative_to(prefix)
            and not prefix.is_relative_to(base) and not root.is_relative_to(base)
            and not {".vst", ".vst3", "compatdata"}.intersection(base.parts),
            f"Нельзя хранить ревизии в {base}")
    for parent in (base, *base.parents):
        require(not any(os.path.lexists(parent / p) for p in ("dosdevices", "system.reg")),
                f"Вложение в префикс {parent}")
    if base.exists():
        private_directory(base.stat(), base)
    return base


def private_directory(info, base):
    require(stat.S_ISDIR(info.st_mode) and info.st_uid == os.getuid() and not info.st_mode & 0o077,
            f"Нужен личный каталог с режимом 0700 {base}")


def read_json(path, limit):
    plain(path)
    require(path.is_file() and path.stat().st_size <= limit, f"Повреждён файл {path}")
    with path.open("rb") as stream:
        raw = stream.read(limit + 1)
    require(len(raw) <= limit, f"Слишком большой файл {path}")
    doc = json.loads(raw)
    require(isinstance(doc, dict), f"Ожидался объект JSON в {path}")
    return doc, hashlib.sha256(raw).hexdigest()


def wrappers(scan, names, targets):
    # Reopen without starting any process. Reject a missing wrapper or
    # a link redirected away from an original Windows plugin.
    found = set()
    for kind, directory in scan.items():
        folder = plain(Path(directory))
        require(folder.is_dir(), f"Нет каталога обёрток {folder}")
        for parent, dirs, files in os.walk(folder, onerror=fail_walk):
            for name in files:
                wrapper = Path(parent) / name
                if wrapper.suffix != ".so":
                    continue
                require(not wrapper.is_symlink() and wrapper.is_file(), f"Подмена обёртки {wrapper}")
                link = (wrapper.with_suffix(".dll") if kind == "vst2" else
                        wrapper.parent.parent / "x86_64-win" / (wrapper.stem + ".vst3"))
                require(link.is_symlink(), f"Нет ссылки {link}")
                target = str(link.resolve(strict=True))
                require(targets.get(target) == kind and target not in found, f"Неправильная цель {link}")
                found.add(target)
    require(found == set(names), "Обёртки больше не соответствуют списку плагинов")


def verified(profile, root, prefix, wine, targets, reply=None):
    info, checksum = read_json(profile / "profile.json", LIMIT)
    require(reply is None or info == reply, "Ответ помощника отличается от profile.json")
    env = info.get("environment")
    require(info.get("profile") == str(profile) and info.get("root") == str(root)
            and isinstance(env, dict) and env.get("WINEPREFIX") == str(prefix),
            "Профиль относится к другой установке или префиксу")
    if wine.name == "proton":
        proton = info.get("proton")
        require(plain(wine).is_file() and isinstance(proton, dict) and proton.get("script") == str(wine),
                "В профиле другой Proton")
    else:
        require(env.get("WINELOADER") == str(wine.resolve(strict=True)), "В профиле другой Wine")
    names = info.get("targets")
    require(isinstance(names, list) and names and all(isinstance(p, str) and p in targets for p in names)
            and len(set(names)) == len(names) == info.get("plugins"),
            "Список плагинов изменился или повреждён")
    if reply is not None:
        require(set(names) == targets.keys(), "Неполный список плагинов после sync")
    kinds = {targets[p] for p in names}
    scan = {k: str(profile / PRIVATE[k]) for k in sorted(kinds)}
    require(info.get("scan") == scan, "Неверные пути сканирования")
    wrappers(scan, names, targets)
    return {"schema": 1, "profile": str(profile), "plugins": len(names), "scan": scan, "sha256": checksum}


def current(pointer, root, prefix, wine, targets):
    if not os.path.lexists(pointer):
        return {}
    saved, _ = read_json(pointer, 65536)
    folder = Path(str(saved.get("profile")))
    require(folder.parent == pointer.parent and re.fullmatch(r"rev-[0-9a-f]{32}", folder.name),
            "Профиль вне хранилища ревизий")
    result = verified(folder, root, prefix, wine, targets)
    require(result == saved, "Изменился профиль или указатель активной ревизии")
    return result


def publish(pointer, result):
    # Never rename the helper's profile: it contains absolute paths.
    out = tempfile.NamedTemporaryFile(dir=pointer.parent, mode="w", encoding="utf-8", delete=False)
    tmp = Path(out.name)
    try:
        with out:
            json.dump(result, out, ensure_ascii=False)
            out.write("\n")
            out.flush()
            os.fsync(out.fileno())
        os.replace(tmp, pointer)
    finally:
        tmp.unlink(missing_ok=True)


def sync(pointer, root, prefix, custom, wine, sources, targets):
    require(targets, "Не найдены VST2/VST3 в стандартных каталогах префикса")
    require(not root.is_relative_to(prefix) and not prefix.is_relative_to(root),
            "Префикс и установка должны находиться в разных каталогах")
    helper = plain(root / "lib/ardour9/dawlab-windows-vst")
    require(helper.is_file() and os.access(helper, os.X_OK)
            and not helper.stat().st_mode & (stat.S_ISUID | stat.S_ISGID | 0o022),
            f"Проверьте установленный помощник {helper}")
    base = pointer.parent
    base.mkdir(mode=0o700, parents=True, exist_ok=True)
    fd = os.open(plain(base), os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        private_directory(os.fstat(fd), base)
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError as exc:
            raise ValueError("Этот профиль уже синхронизируется") from exc
        require(not os.path.lexists(pointer) or (not pointer.is_symlink() and pointer.is_file()),
                f"Недопустимый указатель {pointer}")
        folder = base / ("rev-" + uuid.uuid4().hex)
        command = [str(helper), "sync", "--root", str(root), "--prefix", str(prefix),
                   "--profile", str(folder)]
        if custom:
            command += ["--wine", str(wine)]
        for kind, paths in sources.items():
            for path in paths:
                command += ["--" + kind, path]
        proc = subprocess.run(command, cwd=root, env={"PATH": "/usr/bin:/bin", "LC_ALL": "C.UTF-8"},
                              stdin=subprocess.DEVNULL, capture_output=True, timeout=600, check=False)
        require(proc.returncode == 0,
                f"Ошибка sync ({proc.returncode}) {proc.stderr[-2000:].decode('utf-8', 'replace')}")
        require(len(proc.stdout) <= LIMIT, "Слишком большой ответ sync")
        reply = json.loads(proc.stdout)
        require(isinstance(reply, dict), "Ожидался объект JSON от sync")
        require(discover(prefix) == (sources, targets), "Состав плагинов изменился во время sync")
        result = verified(folder, root, prefix, wine, targets, reply)
        publish(pointer, result)
        try:
            os.fsync(fd)
        except OSError as err:
            return result, f"Ревизия активна. Не подтверждена запись каталога на диск. {err}"
        return result, None
    finally:
        os.close(fd)


class Parser(argparse.ArgumentParser):
    def error(self, message):
        raise ValueError(message)


def main(argv=None):
    parser = Parser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--root", help="Корень Studio (по умолчанию из lib/ardour9)")
    parser.add_argument("--prefix", help="Готовый префикс с drive_c")
    parser.add_argument("--wine", help="Абсолютный путь Wine или скрипта proton")
    parser.add_argument("--sync", action="store_true", help="Создать и активировать новую ревизию")
    report = {"schema": 1, "ok": False, "activated": False, "profile": None, "scan": {}, "plugins": 0}
    try:
        args = parser.parse_args(argv)
        data = (absolute(os.environ["XDG_DATA_HOME"]) if os.environ.get("XDG_DATA_HOME")
                else absolute(os.environ.get("HOME", "")) / ".local/share")
        root = plain(absolute(args.root) if args.root is not None else Path(__file__).resolve().parents[2])
        prefix = plain(absolute(args.prefix) if args.prefix is not None else data / "dawlab9/windows/default/pfx")
        wine = absolute(args.wine) if args.wine is not None else root / "runtime/wine/bin/wine"
        pointer = storage(data, root, prefix, wine) / "current.json"
        report.update(root=str(root), prefix=str(prefix), wine=str(wine),
                      active_file=str(pointer), dry_run=not args.sync)
        sources, targets = discover(prefix)
        report.update(sources=sources, candidates=len(targets))
        if not args.sync:
            report.update(current(pointer, root, prefix, wine, targets))
            if report["profile"]:
                report["warning"] = ("Проверены пути обёрток. Комплект Wine и yabridge проверяется "
                                     "при запуске. Если комплект изменился, повторите синхронизацию.")
            elif targets:
                report["warning"] = ("Нет активной ревизии для этой установки, префикса и Wine. "
                                     "После переноса синхронизируйте заново и подтвердите автозапуск.")
        else:
            try:
                result, warning = sync(pointer, root, prefix, args.wine, wine, sources, targets)
            except (OSError, ValueError, RuntimeError, subprocess.TimeoutExpired):
                # The installer or a concurrent writer may have changed
                # files while we were waiting. Never echo a stale snapshot.
                try:
                    sources, targets = discover(prefix)
                    report.update(sources=sources, candidates=len(targets))
                    report.update(current(pointer, root, prefix, wine, targets))
                except (OSError, ValueError, RuntimeError) as err:
                    report["previous_error"] = str(err)
                raise
            report.update(result, activated=True)
            if warning:
                report["warning"] = warning
        report["ok"] = True
    except (OSError, ValueError, RuntimeError, subprocess.TimeoutExpired) as err:
        report["error"] = str(err)
    print(json.dumps(report, ensure_ascii=True))
    return 0 if report["ok"] else 1


if __name__ == "__main__":
    sys.exit(main())
