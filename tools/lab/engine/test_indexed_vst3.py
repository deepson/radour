# SPDX-License-Identifier: GPL-3.0-or-later
"""Extra offline controls for test_live_ui --vst-bank / --lsp-vst --pcm (synthetic only)."""
import json
from pathlib import Path
import shutil
import subprocess as sp
import tempfile
import time
import xml.etree.ElementTree as ET


def check_voice(host, session, expected, payload, lsp=False):
    """Reject stale indices. Verify cold renders with deliberate client delays."""
    module, other = ('lsp-plugins', 'rnnoise') if lsp else ('rnnoise', 'lsp-plugins')
    uid = '647370206B316D202020202062677379' if lsp else 'ABCDEF019182FAEB5765726D526E6E31'
    assert session.name == 'Studio.ardour'
    assert ET.parse(session).find(f"Routes/Route/Processor[@type='vst3'][@unique-id='{uid}']") is not None

    def probe(exe, folder, delay=None):
        file = shutil.copytree(session.parent, folder / 'Studio') / session.name
        with sp.Popen([exe, file, '--verify'], stdin=sp.PIPE, stdout=sp.PIPE, text=True) as worker:
            seq, token = 0, ''
            def call(op, *args, error=None):
                nonlocal seq, token
                print(json.dumps([1, seq, token, 0, op, *args]), file=worker.stdin, flush=True)
                reply = json.loads(worker.stdout.readline())
                assert reply.get('error') == error, (op, reply.get('error'), error)
                if error:
                    return
                seq += 1
                token = reply['version']['instance']
                return reply.get('result')
            call('hello')
            if delay is None:
                call('session.open_offline', error='missing_plugin')
                return
            call('session.open_render_copy')
            time.sleep(delay)
            job = call('export.start', dict(start=0, end=768000, format='wav', bits=32,
                       normalize=False, dither=False, peak=-1., label='Latency', routes=[]))
            deadline = time.monotonic() + 30
            while job['state'] == 'running' and time.monotonic() < deadline:
                time.sleep(.025)
                job = call('export.poll')
            assert job['state'] == 'finished', job
            call('session.close')
            assert worker.wait(timeout=10) == 0
            rendered = file.parent / 'export' / job['folder'] / job['files'][0]
            assert payload(rendered, 'float', 768000) == expected

    with tempfile.TemporaryDirectory() as work:
        root = Path(work).resolve()
        trial = root / 'host'
        index = trial / f'vst3/{module}.v3i'
        index.parent.mkdir(parents=True)
        for link in ('lib', 'lv2'):
            (trial / link).symlink_to(host.parent / link)
        isolated = trial / host.name
        shutil.copy2(host, isolated)
        sibling = host.parent / f'vst3/{other}.v3i'
        if sibling.exists():
            shutil.copy2(sibling, index.parent)
        valid = (host.parent / f'vst3/{module}.v3i').read_text()
        assert uid in valid and 'dawlab-module-stat="' in valid
        probe(isolated, root / 'missing')
        index.write_text('<VST3Cache/>')
        probe(isolated, root / 'incomplete')
        index.write_text(valid.replace(uid, '0' * 32))
        probe(isolated, root / 'uid')
        index.write_text(valid.replace('dawlab-module-stat="', 'dawlab-module-stat="stale'))
        probe(isolated, root / 'stale')
        print('PASS missing, incomplete, incorrect class and stale VST3 index rejected', flush=True)
        for delay in (.025, .175):
            probe(host, root / str(delay), delay)
        print('PASS VST3 master bit-identical with 25 ms and 175 ms extra client delays', flush=True)
