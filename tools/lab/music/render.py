#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Render a closed live working copy through its native graph. Never overwrite a file."""
import argparse
import fcntl
import json
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import sys
import tempfile
import time
import xml.etree.ElementTree as ET


def verify(host, file, *, render=False):
    """Render in the verified session if the host advertises offline export."""
    with subprocess.Popen([host, file, '--verify'], stdin=-1, stdout=-1,
                          text=True, encoding='utf-8') as proc:
        instance = ''
        serial = 0

        def call(op, *args):
            nonlocal instance, serial
            print(json.dumps([1, serial, instance, 0, op, *args]), file=proc.stdin, flush=True)
            data = proc.stdout.readline()
            if not data:
                raise RuntimeError('Не удалось проверить сессию в libardour')
            reply = json.loads(data)
            if 'error' in reply:
                raise RuntimeError(reply['error'])
            instance = reply['version']['instance']
            serial += 1
            return reply.get('result')

        ops = call('hello')['ops']
        # Only the disposable copy created by export() may be detached.
        # Ordinary --verify remains read-only with respect to the snapshot.
        call('session.open_render_copy' if render and 'session.open_render_copy' in ops else 'session.open_offline')
        state = call('session.snapshot')
        score = call('music.snapshot')
        output = None
        if render and 'export.start' in ops:
            # The worker owns a private session copy, including its export folder.
            # Do not reload the same project with a different libardour or buffer.
            start, end = state['start'], state['end']
            job = call('export.start', dict(start=start, end=end, format='wav', bits=32,
                       normalize=False, dither=False, peak=-1., label='Master', routes=[]))
            while job['state'] == 'running':
                time.sleep(.025)
                job = call('export.poll')
            if (job['state'] != 'finished' or job['done'] != end - start
                    or job['files'] != ['Master.wav']
                    or not re.fullmatch(r'Master(?:-[0-9]+)?', job.get('folder', ''))):
                raise RuntimeError(job.get('reason') or 'Неполный экспорт мастера')
            output = file.parent/'export'/job['folder']/'Master.wav'
        call('session.close')
        if proc.wait(timeout=10):
            raise RuntimeError('Ошибка проверки сессии')
        if render:
            return output, score
        return state['end'], score


def render_master(cmd, env, tmp):
    # The Dummy backend accepts and sorts these events on read. Keep other diagnostics intact.
    warning = re.compile(rb"DummyMidiBuffer: it's too late for this event \d+ > \d+\.\n$")
    count = 0
    with subprocess.Popen(cmd, env=env, cwd=tmp, stderr=subprocess.PIPE) as proc:
        for line in proc.stderr:
            line, occurrences = warning.subn(b'', line)
            count += occurrences
            if line:
                sys.stderr.buffer.write(line)
                sys.stderr.flush()
    if count:
        print(f'Dummy MIDI · событий вне порядка временных меток — {count}. '
              'Движок сортирует их при чтении.', file=sys.stderr)
    if proc.returncode:
        raise subprocess.CalledProcessError(proc.returncode, cmd)


def box_root(parent):
    """Match dawlab_kit.h. Do not mix resources from separate kits."""
    for version in (67, 66, 65):
        root = parent / f'DAW-Lab-Linux-{version}'
        if not (root.is_symlink() or root.exists()):
            continue
        if root.resolve() != root or not root.is_dir():
            raise ValueError('Неверный каталог комплекта DAW Lab')
        return root
    raise ValueError('Не найдена библиотека LV2 из комплекта DAW Lab')


def plugin_path(host, studio, tmp, score):
    """Match Surface::include_box_effects. Never scan the application user's plugins."""
    paths = [host/'lv2', studio/'lib/ardour9/LV2']
    # Do not let unrelated plugin discovery affect a deterministic ACE-only
    # export. Use only the DSP families referenced by the verified session.
    families = {'lsp-plugins.lv2': 'http://lsp-plug.in/plugins/lv2/',
                'calf.lv2': 'http://calf.sourceforge.net/plugins/',
                'sapistaEQv2.lv2': 'http://eq10q.sourceforge.net/'}
    uris = {s['uri'] for strip in score['console'] for s in strip['slots']}
    required = {name for name, prefix in families.items() if any(u.startswith(prefix) for u in uris)}
    if required:
        bank = box_root(host.parent.parent)/'lib/ardour9/LV2'
        if host.parent.name != 'GPUI' or bank.resolve() != bank or not bank.is_dir():
            raise ValueError('Не найдена библиотека LV2 из комплекта DAW Lab')
        private = tmp/'bundled-lv2'
        private.mkdir()
        for name in sorted(required):
            folder = bank/name
            if folder.is_symlink() or not (folder/'manifest.ttl').is_file():
                raise ValueError(f'Отсутствует комплект {name}')
            (private/name).symlink_to(folder)
        paths.append(private)
    if any(os.pathsep in str(p) for p in paths):
        raise ValueError('Путь к библиотеке LV2 содержит разделитель списка путей')
    return os.pathsep.join(map(str, paths))


def export(host, studio, source, target):
    if target.suffix.lower() != '.wav' or os.path.lexists(target):
        raise ValueError('Укажите новое имя WAV')
    if source.suffix != '.ardour' or source.is_symlink() or not source.is_file():
        raise ValueError('Выберите снимок .ardour')
    root = source.parent
    if not (root/'.dawlab-copy-v1').is_file():
        raise ValueError('Требуется закрытая копия GPUI')
    with tempfile.TemporaryDirectory() as work:
        tmp = Path(work)
        fd = os.open(root, os.O_RDONLY | os.O_DIRECTORY)
        try:
            fcntl.flock(fd, fcntl.LOCK_SH | fcntl.LOCK_NB)
            for entry in root.rglob('*'):
                mode = entry.lstat().st_mode
                if not (stat.S_ISDIR(mode) or stat.S_ISREG(mode)):
                    raise ValueError('Сессия содержит ссылку или специальный файл')
            folder = shutil.copytree(root, tmp/'copy'/root.name, symlinks=True)
        finally:
            os.close(fd)
        file = folder/source.name
        out, score = verify(host/'dawlab-engine', file, render=True)
        if out is None:
            # Compatibility with older packaged workers without export.start.
            rate = ET.parse(file).getroot().get('sample-rate')
            env = dict(PATH='/usr/bin:/bin', LC_ALL='C', HOME=work, XDG_RUNTIME_DIR=work,
                       LV2_PATH=plugin_path(host, studio, tmp, score))
            for key in ('LADSPA_PATH', 'LXVST_PATH', 'VST_PATH', 'VST3_PATH'):
                env[key] = str(tmp/'empty')
            out = tmp/'master.wav'
            render_master([studio/'bin/dawlab9-export', '-s', rate, '-b', 'float', '-o', out,
                           folder, source.stem], env, tmp)
        # Publish only a complete file. link() fails if someone created target meanwhile.
        with tempfile.TemporaryDirectory(dir=target.parent) as stage:
            complete = Path(stage)/'master.wav'
            shutil.copyfile(out, complete)
            os.link(complete, target)
        print(target)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(prog='./run.sh --music-wav',
                                     description='Экспортировать закрытую копию GPUI в WAV float32.')
    for name in ('host', 'studio'):
        parser.add_argument(name, type=Path, help=argparse.SUPPRESS)
    parser.add_argument('session', type=Path, metavar='СЕССИЯ', help='Путь к файлу .ardour')
    parser.add_argument('wav', type=Path, metavar='WAV', help='Путь к новому файлу .wav')
    args = parser.parse_args()
    try:
        export(args.host.resolve(), args.studio.resolve(), args.session.absolute(), args.wav.absolute())
    except (ValueError, RuntimeError, OSError, subprocess.SubprocessError) as err:
        parser.error(str(err))
