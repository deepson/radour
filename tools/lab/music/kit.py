# SPDX-License-Identifier: GPL-3.0-or-later
"""Build a relocatable LV2 bundle and 48 kHz one-shot kit. No downloads."""
import argparse
import math
from pathlib import Path
import random
import struct
import subprocess
import wave

PADS = ('Kick', 'Snare', 'Closed', 'Open', 'Low', 'Mid', 'Clap', 'Crash')
KEYS = (36, 38, 42, 46, 41, 43, 45, 49)
HERE = Path(__file__).resolve().parent

def factory(j):
    noise = random.Random(j)
    last = 0.
    frames = bytearray()
    for i in range(int(48000 * [.47, .28, .10, .41, .40, .36, .24, .69][j])):
        t = i / 48000
        n = noise.uniform(-1, 1)
        high = n - last
        last = n
        if j in (0, 4, 5):
            f = {0: 52, 4: 99, 5: 147}[j]
            x = .75 * math.sin(math.tau * (f*t + 1.8*(1-math.exp(-91*t)))) * math.exp(-14*t)
        elif j == 1:
            x = (.38*math.sin(math.tau*176*t)*math.exp(-40*t) + .43*n)*math.exp(-24*t)
        elif j == 6:
            x = .46 * n * math.exp(-41 * (t % .012 if t < .036 else t-.036))
        else:
            x = .13*high*math.exp(-{2: 70, 3: 16, 7: 9}[j]*t)
        frames.extend(struct.pack('<hh', *([round(30000*x*min(1,i/16))]*2)))
    return frames

def bank(folder=None):
    data = bytearray(b'OCT1')
    for j, name in enumerate(PADS):
        path = folder / (name + '.wav') if folder else None
        if path and path.is_file():
            with wave.open(str(path)) as f:
                if (f.getframerate() != 48000 or f.getsampwidth() != 2 or f.getnchannels() not in (1, 2)
                        or not 1 <= f.getnframes() <= 240000):
                    raise ValueError(f'{path} — нужен mono/stereo WAV 48 kHz PCM16 до 5 с')
                raw = f.readframes(f.getnframes())
                if len(raw) != f.getnframes()*f.getnchannels()*2:
                    raise ValueError(f'{path} — неполный WAV')
                if f.getnchannels() == 1:
                    raw = b''.join(struct.pack('<hh', x, x) for x, in struct.iter_unpack('<h', raw))
        else:
            raw = factory(j)
        data += struct.pack('<I', len(raw)//4) + raw
    return data

def build(host, lib):
    out = host / 'lv2/octet.lv2'
    out.mkdir(parents=True, exist_ok=True)
    subprocess.run(['g++', '-std=c++17', '-O2', '-fPIC', '-shared', '-DHAVE_LV2_1_18_6',
                    '-I', HERE.parents[2] / 'libs/ardour', HERE / 'octet.cc', lib,
                    '-Wl,--exclude-libs,ALL', '-Wl,-z,defs', '-pthread', '-ldl', '-o', out / 'octet.so'], check=True)
    (out / 'factory.oct').write_bytes(bank())
    ttl = """@prefix lv2: <http://lv2plug.in/ns/lv2core#> .
@prefix doap: <http://usefulinc.com/ns/doap#> .
@prefix pg: <http://lv2plug.in/ns/ext/port-groups#> .
@prefix atom: <http://lv2plug.in/ns/ext/atom#> .
@prefix id: <http://harrisonconsoles.com/lv2/inlinedisplay#> .
@prefix oct: <urn:dawlab:octet#> .
<urn:dawlab:octet> a lv2:Plugin, lv2:InstrumentPlugin ;
  lv2:binary <octet.so> ; doap:name "DAW Lab Octet" ;
  doap:license <https://www.gnu.org/licenses/gpl-3.0.html> ;
  lv2:requiredFeature <http://lv2plug.in/ns/ext/urid#map> ;
  lv2:optionalFeature lv2:hardRTCapable, id:queue_draw ;
  lv2:extensionData <http://lv2plug.in/ns/ext/state#interface>, id:interface ;
  lv2:port [ a lv2:InputPort, atom:AtomPort ; lv2:index 0 ; lv2:symbol "events" ; lv2:name "MIDI" ;
    atom:bufferType atom:Sequence ; atom:supports <http://lv2plug.in/ns/ext/midi#MidiEvent> ]"""
    for i in range(16):
        name = PADS[i//2]
        side = ('left', 'right')[i%2]
        ttl += f''',
    [ a lv2:OutputPort, lv2:AudioPort ; lv2:index {1+i} ; lv2:symbol "{name}_{side}" ;
      lv2:name "{name} {side}" ; pg:group oct:{name} ; lv2:designation pg:{side} ]'''
    ttl += ' .\n'
    for name in PADS:
        ttl += f'oct:{name} a pg:StereoGroup, pg:OutputGroup ; lv2:name "{name}" ; lv2:symbol "{name}" .\n'
    (out / 'manifest.ttl').write_text(ttl)

if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('host', type=Path)
    parser.add_argument('lib', type=Path)
    args = parser.parse_args()
    build(args.host, args.lib)
