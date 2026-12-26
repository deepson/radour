#!/usr/bin/python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Remember one confirmed Windows revision per Studio. Only --resume can start Studio."""
import argparse
from contextlib import contextmanager
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import stat
import subprocess
import sys
import uuid


ORIGINAL = "DAWLAB_WINDOWS_DATA_HOME"
SKIP = "DAWLAB_WINDOWS_RESUME_SKIP"
LIMIT = 65536
ERRORS = (ValueError, OSError, RuntimeError, subprocess.TimeoutExpired)


def require(ok, message):
    if not ok:
        raise ValueError(message)


def absolute(value):
    require(isinstance(value, str) and value.startswith("/") and not value.startswith("//")
            and value == str(Path(value)) and ".." not in Path(value).parts
            and not set(":;").intersection(value) and value.isprintable(),
            f"Нужен абсолютный путь без разделителей и переходов {value!r}")
    return Path(value)


def executable(path):
    info = path.lstat()
    require(path.resolve(strict=True) == path and stat.S_ISREG(info.st_mode)
            and info.st_uid in (0, os.getuid()) and os.access(path, os.X_OK)
            and not info.st_mode & (0o022 | stat.S_ISUID | stat.S_ISGID),
            f"Недоверенная программа поставки {path}")
    return path


def unique(pairs):
    data = {}
    for key, value in pairs:
        require(key not in data, f"Повторный ключ JSON {key!r}")
        data[key] = value
    return data


def decode(raw):
    require(0 < len(raw) <= LIMIT, "Недопустимый размер JSON")
    data = json.loads(raw.decode("utf-8"), object_pairs_hook=unique)
    require(isinstance(data, dict), "Ожидался объект JSON")
    return data


def selection(root, record):
    require(set(record) == {"schema", "root", "wine", "prefix", "sha256"}
            and type(record["schema"]) is int and record["schema"] == 1
            and record["root"] == str(root), "Повреждённая запись или другая установка Studio")
    absolute(record["wine"])
    absolute(record["prefix"])
    require(isinstance(record["sha256"], str) and re.fullmatch("[0-9a-f]{64}", record["sha256"]),
            "Нужен полный SHA-256 подтверждённой ревизии")
    return record


def command(root, record):
    # No executable, arguments, or environment map supplied by the profile.
    launcher = executable(root / "lib/ardour9/dawlab-launch-windows")
    return [str(launcher), "--wine", record["wine"], "--prefix", record["prefix"]]


def preview(root, record, parent, *, resume=False):
    home = absolute(parent.get("HOME"))
    data = absolute(parent.get(ORIGINAL) or parent.get("XDG_DATA_HOME") or str(home / ".local/share"))
    require(not re.search(r"\$[A-Za-z_{]", str(data)), "Путь данных содержит переменную Ardour")
    env = {"HOME": str(home), "XDG_DATA_HOME": str(data), "PATH": "/usr/bin:/bin", "LC_ALL": "C.UTF-8"}
    proc = subprocess.run([*command(root, record), "--dry-run"], cwd=root, env=env,
                          stdin=subprocess.DEVNULL, capture_output=True, timeout=75, check=False)
    require(proc.stdout, f"Нет ответа от dawlab-launch-windows, код {proc.returncode}")
    result = decode(proc.stdout)
    require(proc.returncode == 0 and result.get("ok") is True and result.get("dry_run") is True,
            str(result.get("error", "Лаунчер отклонил ревизию")))
    if resume:
        require(result.get("resume_fallback") is True,
                "Обновите dawlab-launch-windows для автоматического запуска")
    require(all(result.get(k) == v for k, v in record.items()) and type(result["schema"]) is int,
            "Активная ревизия или параметры запуска изменились. Подтвердите заново.")
    key = hashlib.sha256(b"\0".join(os.fsencode(record[k]) for k in ("root", "prefix", "wine"))).hexdigest()
    base = data / "dawlab9/windows/scan" / key
    profile = absolute(result.get("profile"))
    changes = result.get("environment")
    require(result.get("active_file") == str(base / "current.json") and profile.parent == base
            and re.fullmatch("rev-[0-9a-f]{32}", profile.name)
            and type(result.get("plugins")) is int and result["plugins"] > 0
            and result.get("start") == str(root / "start.sh")
            and isinstance(changes, dict) and changes.get("WINEPREFIX") == record["prefix"]
            and changes.get("XDG_DATA_HOME") == str(data)
            and changes.get(ORIGINAL) == str(data),
            "Неверные пути ревизии или несовместимый dawlab-launch-windows")
    return {"profile": str(profile), "plugins": result["plugins"]}


@contextmanager
def directory(parent, action):
    config = parent.get("XDG_CONFIG_HOME") or str(absolute(parent.get("HOME")) / ".config")
    path = absolute(config) / "dawlab9"
    require(path.resolve() == path, f"Ссылка в пути конфигурации {path}")
    if action == "remember":
        path.mkdir(mode=0o700, parents=True, exist_ok=True)
    try:
        fd = os.open(path, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    except FileNotFoundError:
        if action == "remember":
            raise
        yield None
        return
    try:
        info = os.fstat(fd)
        require(info.st_uid == os.getuid() and not info.st_mode & 0o022,
                f"Проверьте владельца и права каталога {path}")
        mode = fcntl.LOCK_EX if action in ("remember", "forget") else fcntl.LOCK_SH
        try:
            fcntl.flock(fd, mode | fcntl.LOCK_NB)
        except BlockingIOError as error:
            raise ValueError("Настройка запуска занята. Повторите позже.") from error
        yield fd
    finally:
        os.close(fd)


def exists(fd, name):
    if fd is None:
        return False
    try:
        info = os.stat(name, dir_fd=fd, follow_symlinks=False)
    except FileNotFoundError:
        return False
    require(stat.S_ISREG(info.st_mode) and info.st_uid == os.getuid() and info.st_nlink == 1
            and stat.S_IMODE(info.st_mode) == 0o600, "Нужна личная запись 0600 без ссылок")
    return True


def read(fd, name):
    raw = os.open(name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=fd)
    with os.fdopen(raw, "rb") as stream:
        return decode(stream.read(LIMIT + 1))


def publish(fd, name, record):
    raw = (json.dumps(record, ensure_ascii=False, sort_keys=True) + "\n").encode()
    require(len(raw) <= LIMIT, "Слишком большая запись запуска")
    temp = ".windows-" + uuid.uuid4().hex + ".tmp"
    handle = os.open(temp, os.O_CREAT | os.O_EXCL | os.O_WRONLY | os.O_NOFOLLOW, 0o600, dir_fd=fd)
    try:
        with os.fdopen(handle, "wb") as stream:
            os.fchmod(handle, 0o600)
            stream.write(raw)
            stream.flush()
            os.fsync(handle)
        os.replace(temp, name, src_dir_fd=fd, dst_dir_fd=fd)
    except BaseException:
        os.unlink(temp, dir_fd=fd)
        raise


def sync_directory(fd, reply):
    try:
        os.fsync(fd)
    except OSError as error:
        # The rename/unlink has already committed.
        reply["warning"] = f"Изменение применено. Сохранность после сбоя питания не подтверждена. {error}"


def apply(root, args, parent, reply):
    name = "windows-resume-" + hashlib.sha256(os.fsencode(root)).hexdigest() + ".json"
    if args.action == "remember":
        record = selection(root, {"schema": 1, "root": str(root), "wine": args.wine,
                                  "prefix": args.prefix, "sha256": args.confirm_sha256})
        # A failed confirmation must not even create the settings directory.
        details = preview(root, record, parent)
    with directory(parent, args.action) as fd:
        present = exists(fd, name)
        reply["remembered"] = present
        if args.action == "forget":
            if present:
                os.unlink(name, dir_fd=fd)
                sync_directory(fd, reply)
            reply.update(remembered=False, changed=present)
            return
        if args.action == "remember":
            publish(fd, name, record)
            sync_directory(fd, reply)
            reply.update(record)
        elif present:
            record = selection(root, read(fd, name))
            reply.update(record)
            details = preview(root, record, parent, resume=args.action == "resume")
        else:
            return
        reply.update(details, valid=True, remembered=True)
        if args.action == "resume":
            argv = [*command(root, record), "--resume-confirmed", "--confirm-sha256", record["sha256"]]
            os.execve(argv[0], argv, parent)


class Parser(argparse.ArgumentParser):
    def error(self, message):
        raise ValueError(message)


def parse(argv):
    parser = Parser(description="Запомнить проверенную ревизию Windows VST для следующего запуска Studio",
                    allow_abbrev=False)
    mode = parser.add_mutually_exclusive_group(required=True)
    for action in ("remember", "status", "forget", "resume"):
        mode.add_argument("--" + action, dest="action", action="store_const", const=action)
    parser.add_argument("--wine")
    parser.add_argument("--prefix")
    parser.add_argument("--confirm-sha256")
    args = parser.parse_args(argv)
    provided = (args.wine, args.prefix, args.confirm_sha256)
    require(all(provided) if args.action == "remember" else all(v is None for v in provided),
            "Только --remember требует --wine, --prefix и --confirm-sha256")
    return args


def main(argv=None):
    reply = {"schema": 1, "ok": False, "remembered": None, "valid": False}
    try:
        args = parse(argv)
        here = Path(__file__).resolve().parent
        root = absolute(str(here.parent.parent))
        require(here == root / "lib/ardour9", "Запустите помощник из lib/ardour9 установленной Studio")
        reply.update(action=args.action, root=str(root))
        parent = dict(os.environ)
        if args.action == "resume":
            require(not parent.get(SKIP) and not parent.get(ORIGINAL), "Повторный --resume запрещён")
            starter = executable(root / "start.sh")
        try:
            apply(root, args, parent, reply)
            reply["ok"] = True
        except ERRORS as error:
            reply.update(error=str(error), valid=False)
        if args.action == "resume":
            # No record or failed preflight. Re-enter exactly once in normal mode.
            if not reply["ok"]:
                try:
                    print(json.dumps(reply), file=sys.stderr, flush=True)
                except OSError:
                    pass  # A closed diagnostic pipe must not prevent normal startup.
            os.execve(starter, [str(starter)], {**parent, SKIP: "1"})
    except ERRORS as error:
        reply.update(ok=False, error=str(error))
    print(json.dumps(reply, ensure_ascii=True))
    return 0 if reply["ok"] else 1


if __name__ == "__main__":
    sys.exit(main())
