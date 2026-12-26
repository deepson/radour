#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Linux x86_64. Isolated DAW Lab config/paths probe. No display, Wine, real host or audio device."""
import argparse
import ast
import hashlib
import json
import os
from pathlib import Path
import re
import resource
import runpy
import subprocess
import tempfile

HERE = Path(__file__).resolve().parent


def build_probe(source, tmp):
    build = source / 'build'
    cache = {}
    for line in (build / 'c4che/_cache.py').read_text().splitlines():
        key, _, value = line.partition(' = ')
        if key in {'CXX', 'CXXFLAGS', 'DEFINES'} or key.startswith('INCLUDES_'):
            cache[key] = ast.literal_eval(value)
    dirs = [source / 'libs/ardour/test', source / 'libs', build / 'libs']
    for root in (source / 'libs', build / 'libs'):
        for sub in ('', 'ctrl-interface', 'tk'):
            dirs.extend(p for p in (root / sub).iterdir() if p.is_dir())
    for key, paths in cache.items():
        if key.startswith('INCLUDES_'):
            dirs.extend(p for p in paths if p)
    args = cache['CXX'] + ['-I' + str(d) for d in dict.fromkeys(dirs)] + cache['CXXFLAGS']
    args += ['-D' + d for d in cache['DEFINES']]
    args += ['-O0', '-Wno-deprecated-declarations', '-pthread', HERE / 'test_profile_data.cc',
             'libs/ardour/test/test_ui.cc']
    if any(d.startswith('LXVST_SUPPORT') for d in cache['DEFINES']):
        args.append('libs/ardour/test/dummy_lxvst.cc')
    for name in ('ardour', 'pbd', 'evoral', 'temporal'):
        args += ['-Lbuild/libs/' + name, '-l' + name]
    env = dict(PATH='/usr/bin:/bin', HOME=str(tmp), LC_ALL='C.UTF-8', TMPDIR=str(tmp))
    args += subprocess.check_output(['pkg-config', '--libs', 'giomm-2.4', 'libxml-2.0'], text=True, env=env).split()
    search = set()
    mounts = []
    for lib in sorted((build / 'libs').rglob('lib*.so')):
        rel = lib.relative_to(build / 'libs')
        if rel.parts[0] in ('backends', 'surfaces', 'plugins', 'vamp', 'LV2'):
            continue
        search.add(str(lib.parent))
        info = subprocess.check_output(['readelf', '-d', lib], text=True, env=env)
        soname = re.search(r'SONAME.*?\[([^\]/]+)\]', info)
        if lib.name == 'libardourcp.so':
            mounts += ['--ro-bind', lib.resolve(), '/studio/lib/ardour9/' + lib.name]
        elif soname or rel.parts[0] == 'panners':
            name = 'panners/' + lib.name if rel.parts[0] == 'panners' else soname[1]
            mounts += ['--ro-bind', lib.resolve(), '/studio/lib/ardour9/' + name]
    env['LD_LIBRARY_PATH'] = os.pathsep.join(sorted(search))
    subprocess.run(args + ['-o', tmp / 'test'], cwd=source, env=env, check=True)
    return mounts + ['--ro-bind', build / 'libs/backends/dummy/libdummy_audiobackend.so',
                     '/studio/lib/ardour9/backends/libdummy_audiobackend.so']


def jail():
    return ['bwrap', '--unshare-all', '--die-with-parent', '--new-session', '--clearenv',
            '--symlink', 'usr/lib', '/lib', '--symlink', 'usr/lib', '/lib64',
            '--dev', '/dev', '--proc', '/proc', '--tmpfs', '/tmp']


def bridge_test(studio, tmp):
    code = HERE / 'test_profile_data_loader.cc'
    exe, stub = tmp / 'probe', tmp / 'marker.so'
    for opts, target in (([], exe), (['-fPIC', '-shared', '-DMARKER'], stub)):
        subprocess.run(['g++', '-std=c++17', *opts, code, '-ldl', '-o', target], check=True,
                       env={'PATH': '/usr/bin:/bin', 'HOME': str(tmp), 'TMPDIR': str(tmp)})
    empty = tmp / 'not-an-executable'
    empty.write_bytes(b'')
    empty.chmod(0o700)
    cases = 0
    for kind in ('vst2', 'vst3'):
        cmd = jail() + ['--chdir', '/tmp', '--dir', '/home', '--dir', '/data', '--ro-bind', exe, '/probe', '--ro-bind',
                        studio / f'runtime/yabridge/libyabridge-chainloader-{kind}.so', '/scan/chain.so']
        for name in ('ld-linux-x86-64.so.2', 'libc.so.6', 'libstdc++.so.6', 'libgcc_s.so.1', 'libm.so.6', 'libdl.so.2'):
            cmd += ['--ro-bind', (Path('/usr/lib') / name).resolve(strict=True), '/usr/lib/' + name]
        lib = f'libyabridge-{kind}.so'
        cmd += ['--setenv', 'HOME', '/home', '--setenv', 'PATH', '/bridge:/wine:/usr/bin:/bin',
                '--setenv', 'DAWLAB_YABRIDGE_LIBDIR', '/bridge', '--ro-bind', stub, '/bridge/' + lib,
                '--symlink', '/bridge/' + lib, '/revision/data/yabridge/' + lib,
                '--ro-bind', empty, '/bridge/yabridge-host.exe',
                '--symlink', '/bridge/yabridge-host.exe', '/revision/data/yabridge/yabridge-host.exe']
        outside = ['--setenv', 'PATH', '/usr/bin']
        installed = ['--ro-bind', stub, '/data/yabridge/' + lib, '--ro-bind', empty, '/data/yabridge/yabridge-host.exe']
        # All positive cases terminate in the marker's constructor before any host call.
        for mode, data, extra, expected in (
            ('fallback_home', None, [], '/bridge'),
            ('no_host', '/data', outside, None),
            ('revision', '/revision/data', [], '/bridge'),
            ('revision_only', '/revision/data', outside, '/revision/data/yabridge'),
            ('original', '/data', [], '/bridge'),
            ('ld_path', '/data', outside + ['--setenv', 'LD_LIBRARY_PATH', '/bridge:/lib'], '/bridge'),
            ('installed', '/data', outside + installed, '/data/yabridge'),
            ('other_copy', '/data', installed, '/bridge'),
        ):
            xdg = ['--setenv', 'XDG_DATA_HOME', data] if data else []
            proc = subprocess.run(cmd + extra + xdg + ['--', '/probe', kind], capture_output=True,
                                  env={'PATH': '/usr/bin:/bin'}, text=True, timeout=10)
            if expected:
                ok = proc.returncode == 0 and proc.stdout.strip() == f'selected={expected}/{lib}'
            else:
                ok = proc.returncode == 42 and f"Could not find '{lib}'" in proc.stderr
            assert ok, (kind, mode, proc.returncode, proc.stdout, proc.stderr)
            cases += 1
    return cases


def put(path, content=b'marker'):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(content)


def fixture(work, defaults):
    home = work / 'home'
    data, cfg, cache = (home / p for p in (('.local/share', '.config', '.cache') if defaults
                                           else ('Данные', 'Настройки', 'Кэш')))
    for p in (home / 'Мои проекты', work / 'native2', work / 'native3', work / 'bin', work / 'run', data):
        p.mkdir(parents=True, mode=0o700, exist_ok=True)
    put(cfg / 'dawlab9/dawlab-9.8.keys', b'<Keybindings/>')
    put(cfg / 'dawlab9/midi_maps/Voice.map', b'<ArdourMIDIBindings/>')
    put(cfg / 'dawlab9/.translate', b'1')
    put(cache / 'dawlab9/vst/keep', b'persistent cache')
    put(data / 'sounds/clips/keep')
    put(data / 'dawlab/demo_sessions/keep')
    put(home / '.gtk-bookmarks')
    put(data / 'recently-used.xbel', b'<xbel version="1.0"/>')
    parent = dict(HOME=str(home), PATH=f'{work}/bin:/usr/bin:/bin', XDG_RUNTIME_DIR=str(work / 'run'),
                  LC_ALL='ru_RU.UTF-8', LANGUAGE='ru', TZ='UTC', OMP_NUM_THREADS='1', TMPDIR='/tmp',
                  LXVST_PATH=str(work / 'native2'), VST3_PATH=str(work / 'native3'))
    for key in ('LV2', 'LADSPA', 'VAMP', 'CLAP', 'VST'):
        parent[key + '_PATH'] = '/empty'
    if not defaults:
        parent.update(XDG_DATA_HOME=str(data), XDG_CONFIG_HOME=str(cfg), XDG_CACHE_HOME=str(cache))
    return parent, data, cfg / 'dawlab9', cache / 'dawlab9'


def revision(api, data, digit):
    root, prefix = Path('/studio'), data / 'dawlab9/windows/default/pfx'
    wine = root / 'runtime/wine/bin/wine'
    wine_env = {'WINEPREFIX': str(prefix), 'WINELOADER': str(wine), 'WINESERVER': str(wine.parent / 'wineserver')}
    key = hashlib.sha256(b'\0'.join(map(os.fsencode, (root, prefix, wine)))).hexdigest()
    base = data / 'dawlab9/windows/scan' / key
    base.mkdir(mode=0o700, parents=True, exist_ok=True)
    folder = base / ('rev-' + digit * 32)
    folder.mkdir(mode=0o700)
    (folder / 'data/yabridge').mkdir(parents=True)
    scan, targets = {}, []
    for kind, suffix in (('vst2', '.dll'), ('vst3', '.vst3')):
        where = folder / api['SCANS'][kind][0]
        scan[kind] = str(where)
        target = prefix / 'drive_c/Test' / ('Voice' + suffix)
        put(target, b'not PE')
        targets.append(str(target))
        if kind == 'vst2':
            wrapper, link = where / 'Voice.so', where / 'Voice.dll'
        else:
            contents = where / 'Voice.vst3/Contents'
            wrapper, link = contents / 'x86_64-linux/Voice.so', contents / 'x86_64-win/Voice.vst3'
        put(wrapper, b'not ELF')
        link.parent.mkdir(parents=True, exist_ok=True)
        link.symlink_to(target)
    manifest = dict(profile=str(folder), plugins=len(targets), scan=scan)
    raw = json.dumps(dict(**manifest, root=str(root), targets=targets, environment=wine_env)).encode()
    put(folder / 'profile.json', raw)
    checksum = hashlib.sha256(raw).hexdigest()
    put(base / 'current.json', json.dumps(dict(**manifest, sha256=checksum, schema=1)).encode())
    assert api['storage'](root, prefix, wine, data) == base
    info, summary, *_ = api['active'](base, root, prefix, checksum)
    api['check_routes'](summary['scan'], info['targets'])
    return root, summary, info['environment']


def engine(studio, tmp, mounts, work, env, mode):
    # Use the shipped launcher, but never mount the editor. Its final exec
    # reaches our probe. No scanner, Wine runtime or real plugins are mounted.
    entry = re.search(r'exec "\$ARDOUR_DLL_PATH/(ardour-[\d.]+)"', (studio / 'start.sh').read_text())
    assert entry, 'unrecognized Studio launcher'
    args = jail() + ['--ro-bind', '/usr/lib', '/usr/lib', '--dir', '/empty', '--dir', '/isolated-profile-test',
                     '--ro-bind', '/usr/bin/bash', '/bin/bash', '--ro-bind', '/usr/bin/readlink', '/usr/bin/readlink',
                     '--ro-bind', studio / 'start.sh', '/studio/start.sh']
    for name in ('lv2', 'ladspa', 'lxvst', 'vst', 'vst3', 'wine', 'yabridge', 'clap', 'ardour9'):
        if (Path('/usr/lib') / name).is_dir():
            args += ['--tmpfs', '/usr/lib/' + name]
    args += mounts + ['--ro-bind', tmp / 'test', '/studio/lib/ardour9/' + entry[1],
                      '--bind', work, work, '--chdir', work]
    for part in ('etc/ardour9', 'share/ardour9/locale', 'share/ardour9/midi_maps', 'share/ardour9/patchfiles'):
        args += ['--ro-bind', studio / part, '/studio/' + part]
    for key, value in dict(env, ARDOUR_CONCURRENCY='1').items():
        args += ['--setenv', key, value]
    proc = subprocess.run(args + ['--', '/studio/start.sh', mode], env={'PATH': '/usr/bin:/bin'},
                          capture_output=True, text=True, encoding='utf-8', errors='replace',
                          stdin=subprocess.DEVNULL, timeout=25)
    reports = [line[7:] for line in proc.stdout.splitlines() if line.startswith('REPORT ')]
    if proc.returncode or len(reports) != 1 or 'CRITICAL' in proc.stderr:
        raise RuntimeError(f'Dummy {mode}, exit {proc.returncode}\n{proc.stdout[-600:]}\n{proc.stderr[-1300:]}')
    return json.loads(reports[0])


def scenario(api, studio, tmp, mounts, policy, seed, defaults):
    work = tmp / f'{policy}-{seed}-{defaults}'
    parent, data, cfg, cache = fixture(work, defaults)
    home = Path(parent['HOME'])
    projects = home / 'Мои проекты'
    markers = {p: p.read_bytes() for p in home.rglob('*') if p.is_file() and p.name != '.translate'}
    clips = None
    indices = None
    redirected = []
    steps = (['native'] if seed != 'fresh' else []) + ['a', 'b', 'restore']
    for i, step in enumerate(steps):
        active = step in ('a', 'b')
        mode = 'read' if i else seed
        # The switch and the message locale are independent inputs to the CLI.
        translated = step != 'native' and not (step == 'b' and defaults)
        put(cfg / '.translate', b'1' if translated else b'0')
        env = parent.copy()
        if step == 'b':
            env['LANGUAGE'] = 'en'
        elif step == 'restore':
            env['LC_ALL'] = 'C'
        current = data
        if active:
            root, summary, wine = revision(api, data, step)
            before = dict(env, WINEPREFIX='/old', LD_LIBRARY_PATH='/old', DAWLAB_WINDOWS_VST2='/old')
            caller = before.copy()
            env, changes = api['studio_environment'](root, summary, wine, caller, data)
            assert caller == before and not env.get('LD_LIBRARY_PATH')
            assert env['PATH'] == '/studio/runtime/yabridge:/studio/runtime/wine/bin:/usr/bin:/bin'
            assert env['DAWLAB_WINDOWS_DATA_HOME'] == str(data)
            assert all(env[k] == value for k, value in wine.items())
            assert all(env[k] == value for k, value in changes.items())
            for kind, (_, key, overlay) in api['SCANS'].items():
                assert env[overlay] == summary['scan'][kind]
                assert env[key] == env[overlay] + ':' + parent[key]
            revision_data = Path(summary['profile']) / 'data'
            if policy == 'preserve':
                env['XDG_DATA_HOME'] = str(data)
            elif policy == 'redirect':
                env['XDG_DATA_HOME'] = str(revision_data)
            current = Path(env.get('XDG_DATA_HOME', data))
            assert current in (data, revision_data)
            redirected.append(current != data)

        report = engine(studio, tmp, mounts, work, env, mode)
        if not i:
            clips = home / 'Samples' if seed == 'custom' else current / 'sounds/clips'
            indices = [Path(report[k]) for k in ('index2', 'index3')]
            for index in indices:
                assert index.parent == cache / 'vst'
                put(index, b'cached index marker')
                markers[index] = b'cached index marker'
        expected = dict(
            backend='Dummy', config=str(cfg), cache=str(cache), data=str(current), xbel=current == data,
            bookmarks=True, locale='/studio/share/ardour9/locale', translated=translated,
            audio='Audio' if step in ('b', 'restore') else 'Аудио', numeric='C',
            bindings=str(cfg / 'dawlab-9.8.keys'), factory_keys='/studio/etc/ardour9/ardour.keys',
            midi=str(cfg / 'midi_maps'), user_map=str(cfg / 'midi_maps/Voice.map'),
            factory_map='/studio/share/ardour9/midi_maps/AKAI_APCmini.map',
            native_vst2=str(home / 'Мои VST2') if i and seed == 'custom' else parent['LXVST_PATH'],
            native_vst3=str(home / 'Мои VST3') if i and seed == 'custom' else parent['VST3_PATH'],
            index2=str(indices[0]), index3=str(indices[1]), recent=str(projects / 'Voice'),
            ports=[['system:playback_2'], ['system:playback_1']], clips=str(clips),
            default_clips=str(current / 'sounds/clips'), demos=str(current / 'dawlab/demo_sessions'),
            env={k: env[k] for k in ('PATH', 'WINEPREFIX', 'DAWLAB_WINDOWS_VST2',
                                     'DAWLAB_WINDOWS_VST3', 'LXVST_PATH', 'VST3_PATH', 'XDG_DATA_HOME') if k in env})
        if i:
            expected.update(recent_root=str(projects), manual=True, saved_clips=str(clips))
        for key, value in expected.items():
            assert report[key] == value, (work.name, step, key, report[key], value)
        assert clips.is_dir() and Path(report['demos']).is_dir()
        assert all(path.read_bytes() == value for path, value in markers.items())
        assert (cfg / '.translate').read_bytes() == (b'1' if translated else b'0')
    assert redirected[0] == redirected[1]
    stale = clips.is_relative_to(data / 'dawlab9/windows/scan')
    assert stale == (seed == 'fresh' and redirected[0])
    return dict(policy=policy, seed=seed, defaults=defaults, processes=len(steps),
                redirected=redirected[0], saved_revision_after_exit=stale)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--source', type=Path, default=HERE.parent.parent.parent, help='integrated source with build/')
    parser.add_argument('--studio', type=Path, required=True, help='Linux distribution with runtime/yabridge')
    parser.add_argument('--launcher', type=Path, help='optional trusted launch_windows.py candidate')
    parser.add_argument('--require-preserved', action='store_true', help='fail if the launcher redirects DAW data')
    args = parser.parse_args()
    if not __debug__:
        parser.error('run without -O')
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    before = dict(os.environ)
    source, studio = args.source.resolve(), args.studio.resolve()
    api = runpy.run_path(str(args.launcher or source / 'tools/lab/distribution/launch_windows.py'))
    with tempfile.TemporaryDirectory(prefix='profile-data-', dir='/tmp') as tmp:
        tmp = Path(tmp)
        mounts = build_probe(source, tmp)
        cases = bridge_test(studio, tmp)
        results = [scenario(api, studio, tmp, mounts, policy, seed, defaults)
                   for policy in ('launcher', 'preserve', 'redirect')
                   for seed, defaults in (('fresh', False), ('fresh', True), ('native', False), ('custom', True))]
    assert dict(os.environ) == before
    print(json.dumps(dict(bridge_cases=cases, parent_unchanged=True, scenarios=results), indent=2))
    if args.require_preserved and any(r['redirected'] for r in results if r['policy'] == 'launcher'):
        raise SystemExit('The active launcher redirects XDG_DATA_HOME')


if __name__ == '__main__':
    main()
