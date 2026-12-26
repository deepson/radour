#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Проверка и локальная установка DAW Lab для текущего пользователя Linux."""
import argparse
from contextlib import contextmanager, ExitStack
import fcntl
import hmac
import importlib.util
import json
import lzma
import os
from pathlib import Path
import re
import stat
import struct
import sys
import tarfile
import tempfile

TOOLS = Path(__file__).resolve().parents[1]
DESKTOP = 'org.dawlab.Studio.desktop'
KEY = '.dawlab-shortcut-key'
ICON = 'share/ardour9/resources/DAWLab-icon_256px.png'
NEW = 'bin/dawlab-new-project'
START = 'start.sh'
WIZARD = 'share/dawlab/new-project/new_project.py'
MENU_ONLY = ('status', 'remove-shortcut')


def require(ok, message):
    if not ok:
        raise ValueError(message)


def acceptance(tools):
    # Load only the explicitly trusted source tree. No imports from the archive.
    spec = importlib.util.spec_from_file_location('box_accept', tools / 'box_acceptance/accept.py')
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def catalog(checks):
    entries = {}
    for name, (folder, digest, manifest) in checks.ARCHIVES.items():
        match = re.fullmatch(r'DAW-Lab-Linux-([0-9]+)', folder)
        require(match and match[1] not in entries, 'Неоднозначная версия в каталоге сборок')
        entries[match[1]] = name, folder, digest, manifest
    return entries


def location(path):
    require(path.is_absolute() and path.anchor == '/' and '..' not in path.parts,
            f'Нужен абсолютный путь без переходов вверх {path}')
    return path


@contextmanager
def directory(path, create):
    # All managed paths descend through physical, trusted directories only.
    system_uid = Path('/').lstat().st_uid  # may be unmapped in a user namespace
    for part in [*reversed(path.parents), path]:
        if create and not os.path.lexists(part):
            part.mkdir(mode=0o700, exist_ok=True)
        info = part.lstat()
        sticky_root = info.st_uid == system_uid and info.st_mode & stat.S_ISVTX
        require(stat.S_ISDIR(info.st_mode) and info.st_uid in (system_uid, os.getuid())
                and (not info.st_mode & 0o022 or sticky_root), f'Небезопасный каталог {part}')
    require(info.st_uid == os.getuid(), f'Каталог должен принадлежать пользователю {path}')
    fd = os.open(path, os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        yield fd
    finally:
        os.close(fd)


def read_owned(path, mode):
    info = path.lstat()
    require(stat.S_ISREG(info.st_mode) and info.st_uid == os.getuid() and info.st_nlink == 1
            and stat.S_IMODE(info.st_mode) == mode and info.st_size <= 32768,
            f'Чужой файл, ссылка или неверные права {path}')
    with os.fdopen(os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK), 'rb') as src:
        require(os.path.samestat(info, os.fstat(src.fileno())), 'Файл заменён')
        return info.st_ino, src.read(32769)


def key_for(prefix, create=False):
    key = prefix / KEY
    if not os.path.lexists(key):
        require(create, f'Не найден ключ владельца ярлыка {key}')
        with os.fdopen(os.open(key, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600), 'wb') as out:
            out.write(os.urandom(32))
            out.flush()
            os.fsync(out.fileno())
    _, secret = read_owned(key, 0o600)
    require(len(secret) == 32, 'Неверный ключ владельца ярлыка')
    return secret


def render(prefix, path, active, previous, inode, secret):
    root = prefix / ('DAW-Lab-Linux-' + active)
    body = f"""[Desktop Entry]
Type=Application
Name=DAW Lab
Exec="{root / START}"
Icon={root / ICON}
Terminal=false
Categories=AudioVideo;Audio;
Actions=NewProject;
X-DAWLab-Active={active}
X-DAWLab-Previous={previous}

[Desktop Action NewProject]
Name=New Project
Name[ru]=Новый проект
Exec="{root / NEW}"
""".encode()
    # Bind the two commands and history to this particular file, including its
    # location. A copied marker or even a byte-identical new file is insufficient.
    tag = hmac.digest(secret, os.fsencode(path) + b'\0' + str(inode).encode() + b'\0' + body, 'sha256')
    return body.replace(b'Type=', b'X-DAWLab-Receipt=' + tag.hex().encode() + b'\nType=', 1)


def shortcut(prefix, path):
    if not os.path.lexists(path):
        return '', '', None
    inode, raw = read_owned(path, 0o644)
    match = re.search(rb'\nX-DAWLab-Active=([0-9]+)\nX-DAWLab-Previous=([0-9]*)\n', raw)
    require(match, f'Чужой ярлык {path}')
    active, previous = (value.decode() for value in match.groups())
    expected = render(prefix, path, active, previous, inode, key_for(prefix))
    require(hmac.compare_digest(raw, expected), f'Ярлык изменён или создан другой установкой {path}')
    return active, previous, inode


def activate(prefix, path, old, target, secret):
    # One atomic change publishes both Exec lines, icon and rollback pointer.
    with tempfile.NamedTemporaryFile(dir=path.parent, prefix='.dawlab-', delete=False) as out:
        temp = Path(out.name)
        try:
            out.write(render(prefix, path, target, old[0], os.fstat(out.fileno()).st_ino, secret))
            out.flush()
            os.fchmod(out.fileno(), 0o644)
            os.fsync(out.fileno())
            require(shortcut(prefix, path) == old, 'Ярлык изменился во время проверки')
            if old[0]:
                os.replace(temp, path)
            else:
                os.link(temp, path)  # fail if another application created it
        finally:
            temp.unlink(missing_ok=True)


def verify(root, entry, tools, checks):
    _, _, digest, manifest = entry
    info = root.lstat()
    require(stat.S_ISDIR(info.st_mode) and info.st_uid == os.getuid() and not info.st_mode & 0o022,
            f'Небезопасный каталог сборки {root}')
    # SHA256SUMS covers bytes, not the owner or group write permissions.
    for item in root.rglob('*'):
        info = item.lstat()
        require(info.st_uid == os.getuid() and (stat.S_ISLNK(info.st_mode) or not info.st_mode & 0o022),
                f'Небезопасные права {item}')
    report = checks.inspect(root, checks.helper(tools / 'audit.py'),
                            checks.helper(tools / 'path_report.py'), manifest, digest)
    if not report['local']:
        issues = [i['code'] for i in report['findings'] if i['level'] == 'error']
        deps = report.get('dependencies', {})
        raise ValueError(f"Проверка не пройдена {issues}, зависимости {deps.get('missing', [])}, "
                         f"версии {deps.get('missing_versions', {})}")
    for name in (START, NEW, ICON, WIZARD):
        file = root / name
        info = file.lstat()
        executable = name in (START, NEW)
        require(stat.S_ISREG(info.st_mode) and info.st_uid == os.getuid()
                and stat.S_IMODE(info.st_mode) == (0o755 if executable else 0o644)
                and os.access(file, os.X_OK if executable else os.R_OK), f'Недоступен {file}')
    return dict(local=True, redistributable=report['redistributable'],
                manifest_sha256=manifest, directory=entry[1])


def install(prefix, archive, entry, tools, checks):
    name, folder, digest, _ = entry
    destination = prefix / folder
    require(not os.path.lexists(destination), f'{folder} уже существует. Используйте verify или switch')
    with tempfile.TemporaryDirectory(dir=prefix, prefix='.dawlab-stage-') as stage:
        root = checks.snapshot(archive, Path(stage), digest, folder)
        result = verify(root, entry, tools, checks)
        require(not os.path.lexists(destination), f'{folder} уже существует')
        os.rename(root, destination)
    return dict(result, archive=name, archive_sha256=digest)


def run(args, checks):
    require(os.getuid() == os.geteuid() != 0, 'Запускайте от обычного пользователя без sudo')
    prefix = location(args.prefix)
    require(str(prefix).isprintable() and not set(':;=%"\\$\x60').intersection(str(prefix)),
            'Путь содержит неподдерживаемые символы для Exec или start.sh')
    cmd = args.command
    installing = cmd == 'install'
    desktop = cmd != 'verify' and not (installing and args.no_activate)
    entries = {} if cmd in MENU_ONLY else catalog(checks)
    if desktop or installing:
        data = os.environ.get('XDG_DATA_HOME') or str(Path.home() / '.local/share')
        path = location(Path(data)) / 'applications' / DESKTOP
        require(not prefix.is_relative_to(path.parent) and not path.parent.is_relative_to(prefix),
                'Разделите каталог приложений XDG и каталог установки')
    target = getattr(args, 'version', '')
    if installing:
        require(args.archive.name in checks.ARCHIVES, 'Архив отсутствует в списке проверяемых сборок')
        target = checks.ARCHIVES[args.archive.name][0].rsplit('-', 1)[1]
    result = dict(command=cmd, prefix=str(prefix))
    with ExitStack() as stack:
        prefix_fd = stack.enter_context(directory(prefix, installing))
        if desktop:
            if cmd in MENU_ONLY and not os.path.lexists(path.parent):
                if cmd == 'remove-shortcut':
                    result['removed'] = False
                return dict(result, shortcut=str(path), active=None, previous=None)
            app_fd = stack.enter_context(directory(path.parent, cmd in ('install', 'switch')))
            old = shortcut(prefix, path)
            result.update(shortcut=str(path), active=old[0] or None, previous=old[1] or None)
            if cmd == 'status':
                return result
            if cmd == 'remove-shortcut':
                if old[0]:
                    require(shortcut(prefix, path) == old, 'Ярлык заменён')
                    path.unlink()
                    os.fsync(app_fd)
                return dict(result, removed=bool(old[0]), active=None, previous=None)
            if cmd == 'rollback':
                require(old[1], 'Нет предыдущей версии')
                target = old[1]
        require(target in entries, 'Допустимые версии ' + ', '.join(entries))
        entry = entries[target]
        if installing:
            result.update(install(prefix, args.archive, entry, args.tools, checks))
            os.fsync(prefix_fd)
        else:
            result.update(verify(prefix / entry[1], entry, args.tools, checks))
        if desktop:
            if old[0] != target:
                try:
                    secret = key_for(prefix, create=not old[0])
                    os.fsync(prefix_fd)
                    activate(prefix, path, old, target, secret)
                except (ValueError, OSError) as exc:
                    raise ValueError(f'Версия {target} на диске. Повторите switch {target}. {exc}') from exc
                os.fsync(app_fd)
                result.update(active=target, previous=old[0] or None)
            else:
                require(shortcut(prefix, path) == old, 'Ярлык заменён')
    return result


def arguments(argv):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--prefix', type=Path, required=True, help='абсолютный каталог установки')
    parser.add_argument('--tools', type=Path, default=TOOLS, help='доверенный каталог tools/lab/distribution')
    sub = parser.add_subparsers(dest='command', required=True)
    add = sub.add_parser('install', help='проверить, распаковать и активировать')
    add.add_argument('archive', type=Path)
    add.add_argument('--no-activate', action='store_true', help='распаковать без изменения меню')
    for command, help_text in [('verify', 'повторить проверку'), ('switch', 'проверить и активировать')]:
        sub.add_parser(command, help=help_text).add_argument('version', help='номер сборки')
    sub.add_parser('status', help='показать назначение ярлыка')
    sub.add_parser('rollback', help='проверить и вернуть предыдущую версию')
    sub.add_parser('remove-shortcut', help='убрать только собственный ярлык')
    return parser.parse_args(argv)


def main(argv=None):
    args = arguments(argv)
    try:
        checks = None
        if args.command not in MENU_ONLY:
            checks = acceptance(args.tools)
            sys.addaudithook(checks.offline)
            require(hasattr(checks, 'ARCHIVES'), 'Нужен обновлённый box_acceptance/accept.py с ARCHIVES')
        result = run(args, checks)
    except (OSError, EOFError, ValueError, tarfile.TarError, lzma.LZMAError, struct.error) as error:
        print(json.dumps(dict(error=str(error)), ensure_ascii=False), file=sys.stderr)
        return 1
    print(json.dumps(result, indent=2, ensure_ascii=False))
    return 0


if __name__ == '__main__':
    sys.exit(main())
