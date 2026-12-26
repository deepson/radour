#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Compare the two neutral Studio captures, independently of native IDs."""
import sys
import hashlib
import xml.etree.ElementTree as ET
from pathlib import Path
from collections import Counter


def extract(path):
    root = ET.parse(path)
    def source(name):
        # The MIDI source counter depends on earlier undo/redo operations.
        if not name.endswith(".mid"):
            return name
        assert name==Path(name).name
        home=path.parent
        candidates=[m for m in home.glob("*/Studio/interchange/Studio/midifiles/"+name)
                    if "IsSection" in (m.parents[3]/"Studio.ardour").read_text()]
        if not candidates:
            candidates=list((home/"midifiles").glob(name))
        digests={hashlib.sha256(f.read_bytes()).hexdigest() for f in candidates}
        assert len(digests)==1,(name,candidates)
        return next(iter(digests))
    origins={e.get("id"):e.get("name") for e in root.findall("Sources/Source")}
    items = Counter()
    for pl in root.findall("Playlists/Playlist"):
        for r in pl.findall("Region"):
            channels = tuple(source(origins[r.get(k)]) for k in sorted(r.keys()) if k.startswith("source-") and k[7:].isdigit())
            assert channels
            items[pl.get("name"),r.get("length"),r.get("start"),channels,
                  r.get("muted"),round(float(r.get("scale-amplitude","1")),6)] += 1
    marks = Counter((loc.get("flags"),loc.get("name"),loc.get("start"),loc.get("end")) for loc in root.findall("Locations/Location"))
    return items, marks


def compare(left,right):
    for kind,a,b in zip(("clips","locations"),extract(left),extract(right)):
        if a!=b:
            print("stock only",list((a-b).items())[:3])
            print("GPUI only",list((b-a).items())[:3])
            raise AssertionError((left.name,kind))
        print("PASS",left.name,kind,sum(a.values()))


if __name__=="__main__":
    stock,run=map(Path,sys.argv[1:])
    for name in ("before","deleted","restored","copy"):
        label="start" if name=="before" else name
        compare(stock/f"stock-section-{label}.ardour",run/f"{name}.ardour")
