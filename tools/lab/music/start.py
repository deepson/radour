#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Stage custom pads only in a temporary template. The live client retains its working copy."""
import argparse
import base64
import json
import struct
import sys
import xml.etree.ElementTree as ET
from pathlib import Path
import shutil
import subprocess
import tempfile
import wave
from kit import bank, PADS

def embed(folder, kit):
    if not kit.is_dir() or not any((kit / (p+'.wav')).is_file() for p in PADS):
        raise ValueError('Укажите каталог хотя бы с одним из WAV-файлов ' + ', '.join(PADS))
    state, = (folder/'plugins').glob('*/state1/state.ttl')
    prefix, data = state.read_text().split('<urn:dawlab:octet#kit> """', 1)
    _, suffix = data.split('"""^^xsd:base64Binary', 1)
    state.write_text(prefix + '<urn:dawlab:octet#kit> """' +
                     base64.encodebytes(bank(kit)).decode('ascii') + '"""^^xsd:base64Binary' + suffix)

def sequence(events, length):
    def vlq(tick):
        raw = [tick & 127]
        while tick >= 128:
            tick >>= 7
            raw.append(128 | (tick & 127))
        return bytes(reversed(raw))
    raw = bytearray()
    last = 0
    for tick, msg in events:
        raw += vlq(tick-last) + bytes(msg)
        last = tick
    raw += vlq(length-last) + b'\xff\x2f\x00'
    return struct.pack('>4sIHHH4sI', b'MThd',6,0,1,1920,b'MTrk',len(raw))+raw

def arrange(folder, info):
    """Replace only the new template, never edit or normalize the user's SMF."""
    file = folder/'Music.ardour'
    xml = ET.parse(file)
    n, d = info['meter']
    bar = 7680*n//d
    length = max(bar, ((info['end']+bar-1)//bar)*bar)
    meter = xml.find('TempoMap/Meters/Meter')
    meter.set('divisions-per-bar',str(n))
    meter.set('note-value',str(d))
    tempos = xml.find('TempoMap/Tempos')
    template = dict(tempos.find('Tempo').attrib)
    tempos.clear()
    rate = int(xml.find('TempoMap').get('superclocks-per-second'))
    for tick, micros in info['tempos']:
        if tick and tick >= length:
            continue
        if tick % (7680//d):
            raise ValueError('Смена темпа вне доли. Откройте импорт в полном редакторе.')
        # Derive superclocks from the same rational map as the SMF reader.
        if tick == 0:
            previous = 0
            elapsed = 0
            period = micros
        elapsed += (tick-previous)*period
        previous, period = tick, micros
        point = ET.SubElement(tempos, 'Tempo', template.copy())
        bpm = str(60000000/micros)
        point.attrib.update(npm=bpm, enpm=bpm, sclock=str(round(elapsed*rate/1920000000)),
                            quarters=f'{tick//1920}:{tick%1920}',
                            bbt=f'{tick//bar+1}|{tick%bar//(7680//d)+1}|0')
    for track, lane in [('Keys','keys'),('Octet','drums')]:
        mid = folder/'interchange/Music/midifiles'/(track+'.mid')
        mid.write_bytes(sequence(info[lane],length))
        pl = xml.find(f'Playlists/Playlist[@name="{track}.1"]')
        for repeat in pl.findall('Region')[1:]:
            pl.remove(repeat)
        for region in [xml.find(f'Regions/Region[@name="{track}"]'),pl.find('Region')]:
            region.set('length',f'b{length}@b0')
    xml.find("Locations/Location[@flags='IsSessionRange']").set("end",f'b{length}')
    # Custom arrangements should not launch unrelated demo clips.
    for slot in xml.findall('.//Trigger[@region]'):
        slot.attrib.pop('region')
        slot.set('name','')
    for key in ['Sources','Regions']:
        parent = xml.find(key)
        for item in list(parent):
            if item.get('name','').removesuffix('.mid') not in ('Keys','Octet'):
                if key=='Sources':
                    name = item.get('name')
                    if name in {'Keys A.mid','Keys B.mid','Octet A.mid','Octet B.mid'}:
                        (folder/'interchange/Music/midifiles'/name).unlink()
                parent.remove(item)
    xml.write(file,encoding='utf-8',xml_declaration=True)

if __name__ == '__main__':
    parser = argparse.ArgumentParser(
        prog='./run.sh --gpui --music', allow_abbrev=False,
        description='Создать музыкальную сессию в GPUI. По умолчанию откроется пример с двумя сценами.',
        epilog='Дополнительно можно указать --mcp или --lua ФАЙЛ. Нужен JACK или PipeWire с JACK, 48 кГц.')
    parser.add_argument('gpui', type=Path, help=argparse.SUPPRESS)
    parser.add_argument('--kit', type=Path, metavar='КАТАЛОГ',
                        help='Заменить звуки Octet файлами WAV PCM16, 48 кГц, до 5 с. Имена — ' +
                             ', '.join(p + '.wav' for p in PADS))
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument('--midi', type=Path, metavar='ФАЙЛ',
                      help='Импорт MIDI 0/1. Канал 10 направляется в Octet, остальные в Keys.')
    mode.add_argument('--blank', action='store_true', help='Начать с восьми пустых тактов.')
    args, rest = parser.parse_known_args()
    with tempfile.TemporaryDirectory() as tmp:
        target = args.gpui/'examples/Music'
        if args.kit or args.midi or args.blank:
            target = shutil.copytree(target,Path(tmp)/'Music')
        if args.midi or args.blank:
            if args.midi:
                output = subprocess.run([args.gpui/'bin/daw-lab','--music-smf',args.midi],stdout=subprocess.PIPE)
                if output.returncode:
                    raise SystemExit(output.returncode)
                info=json.loads(output.stdout)
                if info['skipped']:
                    print('Пропущено системных сообщений MIDI',info['skipped'],file=sys.stderr)
            else:
                info=dict(keys=[],drums=[],meter=[4,4],tempos=[(0,500000)],end=61440)
            try:
                arrange(target,info)
            except ValueError as exc:
                parser.error(str(exc))
        if args.kit:
            try:
                embed(target,args.kit)
            except (wave.Error, EOFError) as exc:
                parser.error(f'Не удалось прочитать WAV в {args.kit} — {str(exc) or "неполный заголовок"}')
            except (ValueError, OSError) as exc:
                parser.error(str(exc))
        raise SystemExit(subprocess.call([args.gpui/'start.sh','--ardour',target/'Music.ardour','--live',*rest]))
