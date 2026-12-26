# SPDX-License-Identifier: GPL-3.0-or-later
"""Build the native inspector and compare its read-only report with rt_check.py."""
import argparse
import ast
import json
import os
from pathlib import Path
import runpy
import shlex
import subprocess
import sys
import tempfile


def compile_and_run(build):
    cache = {}
    for line in (build / 'c4che/_cache.py').read_text().splitlines():
        key, _, value = line.partition(' = ')
        if key in {'CXX', 'CXXFLAGS', 'DEFINES'}:
            cache[key] = ast.literal_eval(value)
    tk = build / 'libs/tk'
    args = cache['CXX'] + cache['CXXFLAGS'] + ['-O0', '-UNDEBUG', '-Wno-deprecated-declarations', '-pthread']
    args += ['-D' + d for d in cache['DEFINES']]
    for root in (Path('libs/tk'), tk):
        args += ['-I' + str(d) for d in root.iterdir() if d.is_dir()]
    packages = ['pangomm-1.4', 'giomm-2.4']
    args += shlex.split(subprocess.check_output(['pkg-config', '--cflags', *packages], text=True))
    libs = shlex.split(subprocess.check_output(['pkg-config', '--libs', *packages], text=True))
    dirs = [tk / n for n in ('ytkmm', 'ydkmm', 'ytk', 'ydk', 'ydk-pixbuf', 'ztkmm', 'ztk')]
    with tempfile.TemporaryDirectory(prefix='dawlab-rt-') as tmp:
        env = dict(os.environ, HOME=tmp, TMPDIR=tmp, XDG_CONFIG_HOME=tmp, XDG_DATA_HOME=tmp,
                   XDG_CACHE_HOME=tmp, LD_LIBRARY_PATH=os.pathsep.join(map(str, dirs)))
        for key in ('DISPLAY', 'WAYLAND_DISPLAY', 'DBUS_SESSION_BUS_ADDRESS'):
            env.pop(key, None)
        source = 'gtk2_ardour/lab_rt_inspector.cc'
        subprocess.run(args + ['-c', source, '-o', Path(tmp) / 'rt.o'], env=env, check=True)
        subprocess.run(args + ['-U__linux__', '-fsyntax-only', source], env=env, check=True)
        test = Path(tmp) / 'test'
        subprocess.run(args + ['tools/lab/test_rt_inspector.cc', *(p / f'lib{p.name}.so' for p in dirs),
                               *libs, '-o', test], env=env, check=True)
        raw = subprocess.check_output([test], env=env, cwd=tmp, text=True, timeout=15)
    return [json.loads(part) for part in raw.split('\x1e') if part]


def check(rt, reports):
    actual, missing, low, boundary, caps, unlimited, no_block, no_rate, no_ram, synthetic, live = reports
    sched = rt['scheduler'](None)
    assert actual['scheduler'] == {key: sched[key] for key in actual['scheduler']}
    for report in reports:
        extra = {'thread_snapshot'} if report is synthetic or report is live else set()
        assert set(report) == {'schema_version', 'scope', 'audio', 'scheduler', 'warnings'} | extra
        assert report['schema_version'] == 1 and report['scope'] == 'linux_control_thread'
        assert set(report['scheduler']) == {'rtprio', 'memlock_bytes', 'cap_sys_nice', 'cap_ipc_lock',
                                            'alsa_default_fifo', 'policy', 'priority'}
        a = report['audio']
        assert set(a) == {'sample_rate_hz', 'block_size_frames', 'period_us', 'device_supported',
                          'compare_at_requested_rate'}
        rate, frames = a['sample_rate_hz'], a['block_size_frames']
        assert a['device_supported'] is None
        def period(n):
            return rt['audio'](rate, n)['period_us'] if rate and n else None

        assert a['period_us'] == period(frames)
        blocks = sorted({32, 64, 128, 256, 512, 1024, frames} - {None})
        assert a['compare_at_requested_rate'] == [{'frames': n, 'period_us': period(n)} for n in blocks]
        assert all(set(w) == {'code'} for w in report['warnings'])

    for report in (synthetic, live):
        threads = report['thread_snapshot']
        assert set(threads) == {'scope', 'studio', 'yabridge', 'incomplete', 'limited'}
        assert threads['scope'] == 'self_and_confirmed_descendants'
        assert not threads['incomplete'] and not threads['limited']
        assert threads['studio']['processes'] == 1
        assert 'private' not in json.dumps(report)
        for role in ('studio', 'yabridge'):
            group = threads[role]
            assert set(group) == {'processes', 'other_policies', 'OTHER', 'FIFO', 'RR'}
            for key in ('OTHER', 'FIFO', 'RR'):
                data = group[key]
                assert set(data) == {'count', 'priority_min', 'priority_max'}
                if data['count']:
                    assert 0 <= data['priority_min'] <= data['priority_max'] <= 99
                else:
                    assert data['priority_min'] is None and data['priority_max'] is None
    t = synthetic['thread_snapshot']
    assert t['studio']['FIFO'] == {'count': 2, 'priority_min': 78, 'priority_max': 80}
    assert t['studio']['other_policies'] == 1
    assert t['yabridge']['RR'] == {'count': 3, 'priority_min': 60, 'priority_max': 67}
    assert t['yabridge']['processes'] == 2 and live['thread_snapshot']['yabridge']['processes'] == 0
    if sched['policy'] in ('OTHER', 'FIFO', 'RR'):
        assert live['thread_snapshot']['studio'][sched['policy']]['count'] >= 1

    assert missing['audio']['sample_rate_hz'] is None and missing['audio']['block_size_frames'] is None
    assert no_rate['audio']['sample_rate_hz'] is None and no_rate['audio']['block_size_frames'] == 64
    assert no_block['audio']['block_size_frames'] is None and no_block['audio']['sample_rate_hz'] == 48000.5
    assert low['scheduler']['policy'] == 'FIFO' and low['scheduler']['priority'] == 42
    assert low['scheduler']['memlock_bytes'] == {'soft': 749, 'hard': 'unlimited'}
    assert unlimited['scheduler']['rtprio'] == {'soft': 'unlimited', 'hard': 'unlimited'}
    assert caps['scheduler']['cap_sys_nice'] and caps['scheduler']['cap_ipc_lock']
    assert [w['code'] for w in missing['warnings']] == ['rtprio_unknown', 'memlock_unknown']
    assert [w['code'] for w in low['warnings']] == ['rtprio_low', 'memlock_limited', 'short_cycle']
    assert not boundary['warnings'] and not unlimited['warnings']
    assert [w['code'] for w in no_ram['warnings']] == ['memlock_limited']
    assert not no_block['warnings'] and not no_rate['warnings']
    assert [w['code'] for w in caps['warnings']] == ['short_cycle']

    # Only the shared warning subset. Never call collect(), kernel(), cpufreq() or components().
    kernel = dict(rt_runtime_us=950000, rt_period_us=1000000, realtime=False)
    freq = dict(scaling_cur_freq_khz=None, energy_performance_preference=None)
    files = dict(wine=False, yabridge_host=False)
    for report in (low, boundary, caps, unlimited, no_ram):
        a = report['audio']
        request = rt['audio'](a['sample_rate_hz'], a['block_size_frames'])
        scheduler = dict(report['scheduler'], rttime_us={'soft': None}, allowed_cpus=None)
        issues = rt['warnings'](scheduler, kernel, freq, files, request, None if report is no_ram else 1000)
        expected = [w['code'] for w in issues if w['code'].startswith(('rtprio_', 'memlock_', 'short_cycle'))]
        assert expected == [w['code'] for w in report['warnings']]


def main():
    if not __debug__:
        raise RuntimeError('Run without python -O')
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--build', type=Path, default=Path('build'))
    parser.add_argument('--reference', type=Path, default=Path('tools/lab/distribution/rt_check.py'))
    options = parser.parse_args()
    build, reference = options.build.resolve(), options.reference.resolve()
    os.chdir(Path(__file__).resolve().parents[2])
    sys.dont_write_bytecode = True
    reports = compile_and_run(build)
    check(runpy.run_path(str(reference)), reports)
    print(f'RT inspector passed: {len(reports)} reports checked against rt_check.py')


if __name__ == '__main__':
    main()
