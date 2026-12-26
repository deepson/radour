# SPDX-License-Identifier: GPL-3.0-or-later
"""Linux. Reuse an existing Waf build, with no GUI or device initialization."""
import argparse
import ast
import os
from pathlib import Path
import subprocess
import tempfile


def flags(build, policy):
    cache = {}
    for line in (build / 'c4che/_cache.py').read_text().splitlines():
        key, _, value = line.partition(' = ')
        if key in {'CXX', 'CXXFLAGS', 'DEFINES', 'MAJOR'} or key.startswith('INCLUDES_'):
            cache[key] = ast.literal_eval(value)
    dirs = ['gtk2_ardour', build / 'gtk2_ardour', policy, 'libs', build / 'libs']
    for root in (Path('libs'), build / 'libs'):
        for sub in ('', 'ctrl-interface', 'tk'):
            dirs.extend(p for p in (root / sub).iterdir() if p.is_dir())
    for key, paths in cache.items():
        if key.startswith('INCLUDES_'):
            dirs.extend(p for p in paths if p)
    args = cache['CXX'] + ['-I' + str(d) for d in dict.fromkeys(dirs)] + cache['CXXFLAGS']
    args += ['-D' + d for d in cache['DEFINES']]
    return args + [f'-DPACKAGE="gtk2_ardour{cache["MAJOR"]}"', '-O0', '-Wno-deprecated-declarations', '-pthread']


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--build', type=Path, default=Path('build'))
    parser.add_argument('--policy-dir', type=Path, default=Path('libs/ardour'))
    options = parser.parse_args()
    build = options.build.resolve()
    policy = options.policy_dir.resolve()
    os.chdir(Path(__file__).resolve().parents[2])
    args = flags(build, policy)
    dirs = {str(p.parent) for p in (build / 'libs').rglob('lib*.so')}
    with tempfile.TemporaryDirectory(prefix='manager-hosts-') as tmp:
        env = dict(os.environ, HOME=tmp, TMPDIR=tmp, XDG_CONFIG_HOME=tmp, XDG_DATA_HOME=tmp,
                   XDG_CACHE_HOME=tmp, LD_LIBRARY_PATH=os.pathsep.join(sorted(dirs)))
        for key in ('DISPLAY', 'WAYLAND_DISPLAY', 'DBUS_SESSION_BUS_ADDRESS'):
            env.pop(key, None)
        # Undefining one macro checks the alternate branch, not a cross-platform build.
        for defines in ([], ['-U__linux__']):
            subprocess.run(args + defines + ['-fsyntax-only', 'gtk2_ardour/plugin_manager_ui.cc'],
                           env=env, check=True)
        print('Manager syntax and Linux guard passed', flush=True)
        sources = ['tools/lab/test_manager_hosts.cc', policy / 'lab_plugin_policy.cc']
        if any(a.startswith('-DLXVST_SUPPORT') for a in args):
            sources.append('libs/ardour/test/dummy_lxvst.cc')
        libs = [build / 'libs' / name / f'lib{name}.so' for name in ('ardour', 'pbd')]
        libs += subprocess.check_output(['pkg-config', '--libs', 'giomm-2.4', 'libxml-2.0'], text=True).split()
        test = Path(tmp) / 'test'
        subprocess.run(args + ['-UNDEBUG', '-ffunction-sections', '-fdata-sections', '-Wl,--gc-sections',
                               *sources, *libs, '-o', test], env=env, check=True)
        subprocess.run([test], env=env, cwd=tmp, check=True)
        print('Manager host target tests passed')


if __name__ == '__main__':
    main()
