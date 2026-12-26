#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Check run.sh selection with an inert fixture and an optional installed kit."""
import argparse
import hashlib
import os
from pathlib import Path
import re
import runpy
import shutil
import subprocess as sp
import tempfile
import xml.etree.ElementTree as ET

ROOT = Path(__file__).resolve().parents[4]


def run(root, home, *args, success=True):
    env = dict(PATH='/usr/bin:/bin', LANG='C.UTF-8', HOME=str(home), PREFIX='/missing')
    result = sp.run([root / 'run.sh', *args], env=env, cwd=home, stdout=sp.PIPE, stderr=sp.PIPE,
                    text=True, timeout=30)
    if bool(result.returncode) == success:
        raise AssertionError((args, result.stderr))
    return result.stdout.strip()


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def test(work, real):
    script = (ROOT / 'run.sh').read_text()
    name = re.search(r'^        name=(DAW-Lab-Linux-\d+)$', script, re.M)[1]
    root = work / 'Каталог с пробелами' / 'git'
    root.mkdir(parents=True)
    kit = root.parent / name
    (kit / 'bin').mkdir(parents=True)
    for file in ('start.sh', 'bin/dawlab-new-project'):
        path = kit / file
        path.write_text('#!/bin/bash\nprintf "%s\\n" "$0" "$#" "$@"\n')
        path.chmod(0o755)
    manifest = kit / 'SHA256SUMS'
    manifest.write_text(''.join(f'{sha(kit / f)}  {f}\n' for f in ('start.sh', 'bin/dawlab-new-project')))
    launch = root / 'run.sh'
    launch.write_text(re.sub(r'manifest=[a-f0-9]{64}', 'manifest=' + sha(manifest), script))
    launch.chmod(0o755)
    assert run(root, work, '--check-box') == f'OK  {kit}'
    assert run(root, work, '--box').splitlines()[1:] == ['0']
    assert run(root, work, '--box', 'Ян 1', '*').splitlines()[1:] == ['2', 'Ян 1', '*']
    assert run(root, work, '--new-project', '--cli').splitlines()[0].endswith('/bin/dawlab-new-project')
    (root / 'local').mkdir()
    kit = kit.rename(root / 'local' / name)
    assert run(root, work, '--check-box') == f'OK  {kit}'
    # Exercise selection from a new-only installation and from upgrades.
    bank = runpy.run_path(str(ROOT / 'tools/lab/music/render.py'))['box_root']
    compiled = work / 'select'
    header = ROOT / 'tools/lab/engine'
    sp.run(['c++', '-std=c++17', '-I', header, '-x', 'c++', '-', '-o', compiled],
           input=b'#include "dawlab_kit.h"\n#include <iostream>\n'
                 b'int main(int, char** a){std::cout << dawlab_kit(a[1]).string();}', check=True)

    def verify(expected):
        host = root / 'local/GPUI/host'
        if expected:
            assert run(root, work, '--check-box') == f'OK  {expected}'
            assert bank(host.parent.parent) == expected
        else:
            assert not run(root, work, '--check-box', success=False)
            try:
                bank(host.parent.parent)
            except ValueError:
                pass
            else:
                raise AssertionError('unsafe kit')
        assert sp.check_output([compiled, host], text=True) == str(expected or '')

    verify(kit)
    middle = shutil.copytree(kit, kit.parent / 'DAW-Lab-Linux-66')
    verify(middle)
    latest = shutil.copytree(kit, kit.parent / 'DAW-Lab-Linux-67')
    verify(latest)
    saved = latest.rename(work / 'other')
    latest.symlink_to(middle)
    verify(None)
    latest.unlink()
    latest.symlink_to(work / 'absent')
    verify(None)
    latest.unlink()
    middle.rename(work / 'older')
    kit.rename(work / 'oldest')
    verify(None)
    saved.rename(latest)
    verify(latest)
    kit = latest
    print('PASS  C++, Python and shell agree on 65, 66, 67, 67 alone, absent, symlink, dangling')
    (kit / 'start.sh').write_text('#!/bin/bash\necho BAD\n')
    assert not run(root, work, '--box', success=False)
    (kit / 'SHA256SUMS').write_text(f"{sha(kit / 'start.sh')}  start.sh\n")
    assert not run(root, work, '--box', success=False)
    print('PASS  local/sibling selection, arguments and changed payload / manifest')
    if real:
        print(run(ROOT, work, '--check-box'))
        out = run(ROOT, work, '--new-project', '--cli', '--folder', work, '--name', 'Роли 1')
        session = work / 'Роли 1' / 'Роли 1.ardour'
        assert out.splitlines()[0] == str(session)
        before = sha(session)
        routes = {route.get('name') for route in ET.parse(session).findall('./Routes/Route')}
        assert {'Ника', 'Ян', 'Голоса', 'Комната', 'M&E'} <= routes, routes
        run(ROOT, work, '--new-project', '--cli', '--folder', work, '--name', 'Роли 1', success=False)
        assert before == sha(session) and not list(work.rglob('*.wav'))
        print('PASS  two roles, buses, no pre-recorded audio, no overwrite')


if __name__ == '__main__':
    cli = argparse.ArgumentParser()
    cli.add_argument('--installed', action='store_true')
    with tempfile.TemporaryDirectory() as tmp:
        test(Path(tmp).resolve(), cli.parse_args().installed)
