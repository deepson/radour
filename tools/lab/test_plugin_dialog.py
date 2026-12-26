# SPDX-License-Identifier: GPL-3.0-or-later
"""Build the native dialog and test its policy model without initializing GTK."""
import argparse
import ast
import os
from pathlib import Path
import shlex
import subprocess
import tempfile


def flags(build, policy):
    cache = {}
    for line in (build / 'c4che/_cache.py').read_text().splitlines():
        key, _, value = line.partition(' = ')
        if key in {'CXX', 'CXXFLAGS', 'DEFINES'}:
            cache[key] = ast.literal_eval(value)
    dirs = [Path('gtk2_ardour'), policy]
    for root in (Path('libs/tk'), build / 'libs/tk'):
        dirs.extend(p for p in root.iterdir() if p.is_dir())
    args = cache['CXX'] + ['-I' + str(d) for d in dirs] + cache['CXXFLAGS']
    args += ['-D' + d for d in cache['DEFINES']]
    args += ['-O0', '-UNDEBUG', '-Wno-deprecated-declarations', '-pthread']
    args += shlex.split(subprocess.check_output(
        ['pkg-config', '--cflags', 'pangomm-1.4', 'giomm-2.4'], text=True))
    return args


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--build', type=Path, default=Path('build'))
    parser.add_argument('--policy-dir', type=Path, default=Path('libs/ardour'))
    options = parser.parse_args()
    build = options.build.resolve()
    policy = options.policy_dir.resolve()
    os.chdir(Path(__file__).resolve().parents[2])
    args = flags(build, policy)
    tk = build / 'libs/tk'
    libraries = [tk / name for name in ('ytkmm', 'ydkmm', 'ytk', 'ydk', 'ydk-pixbuf', 'ztkmm', 'ztk')]
    libs = shlex.split(subprocess.check_output(
        ['pkg-config', '--libs', 'pangomm-1.4', 'giomm-2.4'], text=True))
    with tempfile.TemporaryDirectory(prefix='dawlab-dialog-') as tmp:
        root = Path(tmp)
        env = dict(os.environ, HOME=tmp, TMPDIR=tmp, XDG_CONFIG_HOME=str(root / 'config'),
                   XDG_DATA_HOME=str(root / 'data'), XDG_CACHE_HOME=str(root / 'cache'),
                   LD_LIBRARY_PATH=os.pathsep.join(map(str, libraries)))
        for key in ('DISPLAY', 'WAYLAND_DISPLAY', 'DBUS_SESSION_BUS_ADDRESS'):
            env.pop(key, None)
        subprocess.run(args + ['-c', 'gtk2_ardour/lab_plugin_dialog.cc', '-o', root / 'dialog.o'],
                       env=env, check=True)
        print('Standalone dialog compiled', flush=True)
        # One translation unit includes the private draft model and the complete YTK dialog.
        test = root / 'test'
        subprocess.run(args + ['tools/lab/test_plugin_dialog.cc', policy / 'lab_plugin_policy.cc',
                               *(d / f'lib{d.name}.so' for d in libraries), *libs, '-o', test],
                       env=env, check=True)
        subprocess.run([test, root], cwd=root, env=env, check=True)
        print('Headless dialog policy tests passed')


if __name__ == '__main__':
    main()
