#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Render the generated 120 BPM fixture with stock and fork. Test actual LV2 state and fan-out."""
import argparse
import array
import hashlib
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import wave
import xml.etree.ElementTree as ET
from kit import HERE, PADS
from start import embed
sys.path.insert(0,str(HERE.parent))
from test_pcm import run, payload, STUDIO_BIN

def check(tmp, base, host):
    def export(label, stock=False, solo=None, silence=False):
        root=tmp/label
        folder=shutil.copytree(base,root/'Music')
        file=folder/'Music.ardour'
        tree=ET.parse(file)
        if solo is not None:
            for name in ('Keys',*PADS):
                if name!=solo:
                    amp=tree.find(f'Routes/Route[@name="{name}"]/Processor[@type="amp"]/Controllable[@name="gaincontrol"]')
                    amp.set('value','0')
            tree.write(file,encoding='utf-8')
        if silence:
            with wave.open(str(root/'Kick.wav'),'wb') as w:
                w.setparams((1,2,48000,0,'NONE',''))
                w.writeframes(bytes(2048))
            embed(folder,root)
        target=root/'render.wav'
        binary=Path('/usr/bin/ardour9-export') if stock else STUDIO_BIN/'dawlab9-export'
        lv2=Path('/usr/lib/ardour9/LV2') if stock else STUDIO_BIN.parent/'lib/ardour9/LV2'
        out=run(root/'profile',binary,'-s','48000','-b','float','-o',target,folder,'Music',
                lv2=str(host/'lv2')+':'+str(lv2))
        data=payload(target,'float',768000)
        peak=max(map(abs,array.array('f',data)))
        print(label, f'{peak:.5f}', hashlib.sha256(data).hexdigest()[:16],flush=True)
        if peak==0 and solo!='none' and not silence:
            raise AssertionError(out[-500:])
        assert peak<1.0,peak
        return data
    reference=export('stock',True)
    result=export('fork')
    assert result==reference, 'Stock and fork PCM differ'
    assert not any(export('muted',solo='none')), 'Direct output bypasses stems'
    assert not any(export('kit',solo='Kick',silence=True)), 'Embedded replacement sample ignored'
    stems=[export(name,solo=name) for name in PADS]
    assert len(set(stems))==len(PADS)
    assert export('stock-kick',True,solo='Kick')==stems[0]
    assert export('keys-alone',solo='Keys')!=result
    print('PASS native synth, 8 stereo pairs, embedded WAV, no dry bypass, stock float PCM')

def check_edited(tmp, report, host):
    """Render the saved UI edit after changing the tempo, meter, CC, notes and kick gain."""
    matches = [p for p in report.glob('dawlab-*/Music/Music.ardour')
               if ET.parse(p).find('TempoMap/Tempos/Tempo').get('npm') == '108']
    file, = matches
    master = tmp/'master.wav'
    launcher = HERE.parents[2]/'run.sh'
    cmd = [launcher,'--music-wav',file,master]
    subprocess.run(cmd, check=True, timeout=90)
    result = payload(master,'float',853333)
    assert subprocess.run(cmd, capture_output=True, timeout=10).returncode
    assert payload(master,'float',853333) == result
    folder = shutil.copytree(file.parent,tmp/'reference/Music')
    ref = tmp/'reference.wav'
    run(tmp/'reference-profile','/usr/bin/ardour9-export','-s','48000','-b','float','-o',ref,
        folder,'Music',lv2=str(host/'lv2')+':/usr/lib/ardour9/LV2')
    assert result == payload(ref,'float',853333) and any(result)
    print('PASS 853333 frames after GPUI edits, existing target protected',hashlib.sha256(result).hexdigest())

if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('fixture',type=Path)
    parser.add_argument('host',type=Path)
    parser.add_argument('--report',type=Path,help='output of test_live_ui.py --music --launcher --report')
    args=parser.parse_args()
    with tempfile.TemporaryDirectory() as work:
        check(Path(work),args.fixture.resolve(),args.host.resolve())
        if args.report:
            check_edited(Path(work),args.report.resolve(),args.host.resolve())
