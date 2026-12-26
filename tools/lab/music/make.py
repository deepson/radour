#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Build a self-contained synthetic Ardour music session from the bundled instruments."""
import argparse
from pathlib import Path
import struct
import sys
import tempfile
import xml.etree.ElementTree as ET
from kit import HERE, KEYS

sys.path.insert(0, str(HERE.parent))
from test_pcm import run, STUDIO_BIN

def vlq(x):
    v = [x & 127]
    while x >= 128:
        x >>= 7
        v.append(128 | (x & 127))
    return bytes(reversed(v))

def pattern(drums, variation):
    events = []
    channel = 9 if drums else 0
    def add(step, key, vel, length):
        tick = step*480
        events.append((tick, bytes([0x90+channel, key, vel])))
        events.append((tick+length, bytes([0x80+channel, key, 64])))
    if drums:
        for i, steps in enumerate(([0,6,8,11], [4,12], [0,2,4,6,8,10,12], [14], [10], [13], [12], [0])):
            for s in steps:
                if variation == 1 and i>=4:
                    continue
                add(s, KEYS[i], (105 if i==0 else 76) - s%4*6, 200)
        if variation == 2:
            for s in (3,7,15):
                add(s, 38, 48, 240)
    else:
        events.extend([(0,b'\xb0\x01\x20'),(3840,b'\xb0\x01\x48'),(6000,b'\xb0\x01\x00')])
        for i, key in enumerate([[60,63,67,70,72,70,67,63],[55,60,63,67,65,63,60,58],[58,62,65,69,70,74,72,65]][variation]):
            add(2*i,key,85-i%4*7,760)
        add(0,48+variation*2,66,3560)
        add(8,51+variation*2,68,3560)
    payload = bytearray()
    last = 0
    for tick, ev in sorted(events):
        payload += vlq(tick-last)+ev
        last = tick
    payload += vlq(7680-last)+b'\xff\x2f\x00'
    return struct.pack('>4sIHHH4sI', b'MThd',6,0,1,1920,b'MTrk',len(payload))+payload

def seed(folder, host):
    with tempfile.TemporaryDirectory() as temp:
        tmp = Path(temp)
        run(tmp/'create',STUDIO_BIN/'dawlab9-new_session','-m','2','-s','48000',folder)
        run(tmp/'prepare',STUDIO_BIN/'ardour9-lua',HERE/'prepare.lua',folder,folder.name,
            lv2=str(host/'lv2')+':'+str(STUDIO_BIN.parent/'lib/ardour9/LV2'))

def populate(folder):
    path = folder / (folder.name+'.ardour')
    tree = ET.parse(path)
    root = tree.getroot()
    # Auto-connect may reattach the main output after the Lua fan-out.
    for src,dst in [('Master','Octet'),('Octet','Master')]:
        for port in root.findall(f'Routes/Route[@name="{src}"]/IO/Port'):
            for conn in port.findall('Connection'):
                if conn.get('other','').startswith(dst+'/'):
                    port.remove(conn)
    # A populated TriggerBox otherwise silences the entire arrangement, even on export.
    root.find('Config/Option[@name="triggerbox-overrides-disk-monitoring"]').set('value','0')
    counter = int(root.get('id-counter'))
    def uid():
        nonlocal counter
        counter += 1
        return str(counter)
    for instrument in ('Keys','Octet'):
        r = root.find(f'Routes/Route[@name="{instrument}"]')
        track = r.get('id')
        pl = root.find(f'Playlists/Playlist[@orig-track-id="{track}"]')
        for v in range(3):
            name = instrument+('', ' A', ' B')[v]
            mid = folder/'interchange'/folder.name/'midifiles'/(name+'.mid')
            mid.write_bytes(pattern(instrument=='Octet',v))
            sid = uid()
            ET.SubElement(root.find('Sources'), 'Source', name=mid.name, type='midi',
                          channel='0', id=sid, flags='Writable,CanRename')
            region = {'type':'midi','name':name,'channels':'1','start':'b0','length':'b7680@b0',
                      'opaque':'1','muted':'0','source-0':sid,'master-source-0':sid}
            rid = uid()
            ET.SubElement(root.find('Regions'),'Region',region,id=rid).set('whole-file','1')
            if v:
                slot = r.find(f'.//Trigger[@index="{v-1}"]')
                slot.set('region',rid)
                slot.set('name',name)
            else:
                for k in range(8):
                    region['length'] = 'b7680@b'+str(k*7680)
                    ET.SubElement(pl,'Region',region,id=uid()).set('whole-file','0')
    loc = root.find("Locations/Location[@flags='IsSessionRange']")
    if loc is None:
        loc=ET.SubElement(root.find("Locations"), "Location", id=uid(), name="session", flags="IsSessionRange", locked="0")
    loc.set('start','b0')
    loc.set('end','b61440')
    root.set('id-counter', str(counter+1))
    tree.write(path,encoding='utf-8',xml_declaration=True)
    for f in folder.glob('*.bak'):
        f.unlink()

if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('folder',type=Path)
    parser.add_argument('host',type=Path)
    args = parser.parse_args()
    if args.folder.exists():
        parser.error('Choose a new directory.')
    seed(args.folder.resolve(),args.host.resolve())
    populate(args.folder.resolve())
