#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Read template variants with the same host used for on-close verification."""
import argparse
import json
from pathlib import Path
import shutil
import subprocess
import tempfile
from start import arrange, sequence

from render import verify

def run(root, fixture, client, host):
    smf=root/'song.mid'
    smf.write_bytes(sequence([(0,[255,81,3,7,161,32]), (0,[144,66,100]), (960,[128,66,44]),
                  (7680,[255,81,3,9,39,192]),(7680,[153,36,110]),(8640,[137,36,64])],15360))
    info=json.loads(subprocess.check_output([client,'--music-smf',smf]))
    assert info['tempos']==[[0,500000],[7680,600000]],info
    for name in ('import','blank'):
        dest=shutil.copytree(fixture,root/name/'Music')
        if name=='blank':
            info=dict(keys=[],drums=[],meter=[4,4],tempos=[(0,500000)],end=61440)
        arrange(dest,info)
        (dest/'.dawlab-copy-v1').write_text('Music.ardour')
        frame,score=verify(host,dest/'Music.ardour')
        assert len(score['clips'])==2 and not score['scenes']
        if name=='import':
            assert not score['simple'] and frame==211200,(score['tempos'],frame)
            assert score['tempos'][1]['frame']==96000
            assert score['clips'][0]['notes']==[[0,66,960,100,0,44]]
            assert score['clips'][1]['notes']==[[7680,36,960,110,9,64]]
        else:
            assert frame==768000 and not any(c['notes'] or c['locked'] for c in score['clips'])
        print('PASS', name, frame, score['tempos'])

if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('fixture',type=Path)
    parser.add_argument('client',type=Path)
    parser.add_argument('host',type=Path)
    args=parser.parse_args()
    with tempfile.TemporaryDirectory() as work:
        run(Path(work),args.fixture,args.client,args.host)
