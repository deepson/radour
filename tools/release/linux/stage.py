#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Stage a fresh Linux build. Never archive an installation directory wholesale."""
import argparse
import csv
import hashlib
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess as sp

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
VERSION = (ROOT / 'VERSION').read_text().strip()
HELPERS = {'ardour', 'lv2', 'lib', 'dawlab-ace.so', 'dawlab-editor-display',
           'dawlab-engine', 'dawlab-gtk2-editor', 'dawlab-host-vst2.so',
           'dawlab-host-vst3.so', 'dawlab-lv2-editor', 'dawlab-native-worker'}
SAMPLES = {'Base', 'Studio', 'Music', 'Etude.wav', 'Studio.ass', 'Studio.roles.ass',
           'Studio.mkv', 'grid.mp4', 'grid.srt', 'pattern.lua'}


def require(ok, message):
    if not ok:
        raise SystemExit(message)


def digest(path):
    h = hashlib.sha256()
    with path.open('rb') as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b''):
            h.update(chunk)
    return h.hexdigest()


def inventory(kit):
    # The build writes this list before the user ever opens a session.
    files = {}
    manifest = kit / 'SHA256SUMS'
    require(not manifest.is_symlink() and manifest.is_file(), 'Missing build manifest')
    for line in manifest.read_text().splitlines():
        checksum, _, name = line.partition('  ')
        parts = Path(name).parts
        require(re.fullmatch('[a-f0-9]{64}', checksum) and name not in files
                and parts and parts[0] in ('bin', 'host', 'examples', 'start.sh')
                and '..' not in parts and name == Path(name).as_posix(), 'Bad build manifest')
        files[name] = checksum
    actual = set()
    for part in ('bin', 'examples', 'host', 'start.sh'):
        top = kit / part
        for path in [top, *top.rglob('*')]:
            require(not path.is_symlink(), f'Refusing symlink {path}')
            if path.is_dir():
                continue
            name = path.relative_to(kit).as_posix()
            require(path.is_file() and files.get(name) == digest(path), f'Unexpected or modified {name}')
            actual.add(name)
    require(actual == files.keys(), 'Incomplete kit')
    require({p.name for p in (kit/'host').iterdir()} <= HELPERS,
            'Use a fresh build without Wine, bundled Xvfb or extra plugins')
    require({p.name for p in (kit/'examples').iterdir()} == SAMPLES, 'Unexpected examples')
    require({p.name for p in (kit/'bin').iterdir()} ==
            {'daw-lab', 'daw-video', 'daw-control', 'engine', 'ardour_session'}, 'Unexpected binaries')
    require(sp.check_output([kit/'start.sh', '--version'], text=True).strip() ==
            f'Radour {VERSION}', 'Kit version differs from VERSION')
    require((kit/'start.sh').read_bytes() == (HERE/'start.sh').read_bytes(), 'Outdated launcher')


def install(src, dst):
    require(src.is_file() and not src.is_symlink(), f'Unexpected input {src}')
    dst.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(src, dst)
    dst.chmod(0o755 if src.stat().st_mode & stat.S_IXUSR else 0o644)


def notices(out, vendor):
    for name in ['CREDITS.md', 'CREDITS.ru.md', 'COPYING', 'LICENSE', 'TRANSLATORS',
                 'LICENSES', 'libs/vst3/LICENSE.txt', 'rust-daw/upstream',
                 'rust-daw/vendor/gpui_platform_linux/LICENSE-APACHE',
                 'rust-daw/vendor/gpui_platform_linux/DAWLAB.md']:
        folder = ROOT / name
        for f in (folder.rglob('*') if folder.is_dir() else [folder]):
            if f.is_file():
                install(f, out/f.relative_to(ROOT))
    for f in (ROOT / 'libs').rglob('*'):
        if f.is_file() and f.name.lower().startswith(('copying', 'license', 'notice', 'authors')):
            install(f, out / f.relative_to(ROOT))
    if vendor:
        with (ROOT / 'LICENSES/cargo-linux-x86_64.tsv').open() as stream:
            for row in csv.DictReader(stream, delimiter='\t'):
                if row['source'].startswith('rust-daw/'):
                    continue
                crate = vendor / (row['crate'] + '-' + row['version'])
                require((crate/'.cargo-checksum.json').is_file(), f'Missing dependency {crate.name}')
                for f in crate.rglob('*'):
                    if f.is_file() and f.name.lower().startswith(('license', 'copying', 'notice', 'copyright', 'authors', 'licence')):
                        install(f, out/'cargo'/f.relative_to(vendor))
    (out/'SOURCE.txt').write_text(
        f'Radour {VERSION} · GNU GPL v3. No warranty. See LICENSE, CREDITS.md and LICENSES/.\n'
        f'https://github.com/deepson/radour/releases/tag/v{VERSION}\n'
        f'Use radour-{VERSION}-source.tar.gz and the matching Cargo source archive.\n')


def stage(kit, dest, vendor):
    inventory(kit)
    dest.mkdir(mode=0o755, parents=True, exist_ok=False)
    for name in ('bin', 'host', 'examples', 'start.sh', 'SHA256SUMS'):
        src = kit / name
        if src.is_dir():
            shutil.copytree(src, dest/'GPUI'/name)
        else:
            install(src, dest/'GPUI'/name)
    install(ROOT/'run.sh', dest/'run.sh')
    for f in ['engine/reference.lua', 'engine/edits.lua', 'music/start.py', 'music/kit.py',
              'music/video.py', 'music/render.py']:
        install(ROOT/'tools/lab'/f, dest/'tools/lab'/f)
    for name in ('radour.desktop', 'radour.svg'):
        install(HERE/name, dest/name)
    notices(dest/'licenses', vendor)
    (dest/'RADOUR-VERSION').write_text(VERSION + '\n')
    # A release build may use a private umask. Packages must be readable by users.
    for path in [dest, *dest.rglob('*')]:
        path.chmod(0o755 if path.is_dir() or path.stat().st_mode & 0o111 else 0o644)
    with (dest/'MANIFEST.sha256').open('wb') as stream:
        sp.run(['bash','-euo','pipefail','-c',
                "find . -type f ! -path './MANIFEST.sha256' -printf '%P\\0' | LC_ALL=C sort -z | xargs -0 sha256sum"],
               cwd=dest, stdout=stream, check=True)
    (dest/'MANIFEST.sha256').chmod(0o644)
    print(f'Staged Radour {VERSION} at {dest}')


if __name__ == '__main__':
    args = argparse.ArgumentParser(description=__doc__)
    args.add_argument('kit', type=Path)
    args.add_argument('destination', type=Path)
    args.add_argument('--vendor', type=Path)
    opt = args.parse_args()
    stage(opt.kit.resolve(strict=True), opt.destination, opt.vendor)
