# SPDX-License-Identifier: GPL-3.0-or-later
"""Run with test_live_ui.py --workspace --launcher --ace-ducking in bwrap."""
from pathlib import Path
import math


def exercise(call, invoke, console, view, export):
    assert Path.cwd() == Path("/test") and not Path("/dev/snd").exists()

    def strip(name):
        return next(r for r in console() if r["name"] == name)

    def bus(name):
        call("console.create", kind="bus", channels=2, count=1, name=name, master=True)
        return strip(name)["id"]

    voice = strip("Ника")
    dry, room = bus("Voice"), bus("Room")
    for out, dest, inp in voice["patch"]:
        for target, on in [(dry, True), (dest, False)]:
            call("console.patch", route=voice["id"], target=target, out=out, enabled=on, **{"in": inp})
    assert sorted(strip("Ника")["patch"]) == [[0,dry,0],[1,dry,1]]
    call("console.insert", route=room, uri="urn:ardour:a-reverb", post=False)
    call("console.send", route=dry, target=room, post=True)
    aux, = [s for s in strip("Voice")["slots"] if s.get("aux")]
    call("console.send_gain", route=dry, slot=aux["id"], value=.35)
    before, rev = console(), view()["revision"]
    assert invoke("console.send", route=room, target=dry, post=False)["isError"]
    loop = {"route":room, "target":dry, "out":0, "in":0, "type":"audio",
            "count":2, "mode":"add", "old_target":"", "old_in":0}
    assert invoke("console.patch_bank", **loop)["isError"]
    assert view()["revision"] == rev and console() == before
    for label, route in [("Voice", dry), ("Reverb", room)]:
        data = export(label, route)
        peak = max(map(abs, data))
        assert peak > .001, (label, peak)
        print("PASS", label, "peak", peak, flush=True)

    bed = strip("Этюд")["id"]
    call("console.insert", route=bed, uri="urn:ardour:a-comp", post=False)

    def comp():
        return next(s for s in strip("Этюд")["slots"] if s["uri"] == "urn:ardour:a-comp")

    target = dict(route=bed, slot=comp()["id"])
    for label, value in [("attack", 3.), ("release", 70.), ("threshold", -43.), ("ratio", 8.), ("sidechain", 1.)]:
        port = next(p for p in comp()["controls"] if label in p["label"].lower())
        call("console.value", **target, index=port["index"], value=value)
    # An empty key must already be selected for the reference. Otherwise the
    # compressor would ride on its own material instead of a silent detector.
    call("console.pin_sidechain", **target, enabled=True)
    reference = comp()["pins"]
    assert reference["sc"] == [[]] and reference["keys"] == [[]], reference
    plain = export("Dry", bed)
    call("console.pin_key", **target, source=dry)
    links = comp()["pins"]["keys"]
    assert len(links)==1 and len(links[0])==1 and links[0][0][0]==dry
    duck = export("Duck", bed)

    def level(buf, first, last):
        n = len(buf)//384000
        return sum(f*f for f in buf[first*n:last*n])

    def delta(a,b):
        return 10*math.log10(level(duck,a,b)/level(plain,a,b))

    print("RESULT ACE dB before voice and during",delta(24000,72000),delta(120000,152000),flush=True)
    assert abs(delta(24000,72000)) < .1 and delta(120000,152000) < -4.
    call("edit.undo")
    assert comp()["pins"] == reference
    undo = export("Undo", bed)
    assert max(abs(x-y) for x,y in zip(plain,undo,strict=True)) < 1e-5
    call("edit.redo")
    assert comp()["pins"]["keys"] == links
    other = dict(**target,source=room,**{"in":0})
    rev = view()["revision"]
    assert invoke("console.pin_send", **other)["isError"]
    assert invoke("console.pin_mix", **dict(other,source=dry))["isError"]
    assert view()["revision"]==rev and comp()["pins"]["keys"]==links
    call("console.pin_mix", **other)
    mixed = comp()["pins"]["keys"]
    assert sorted(p[0] for p in mixed[0])==sorted([dry,room])
    assert links[0][0] in mixed[0]
    call("edit.undo")
    assert comp()["pins"]["keys"]==links
    call("edit.redo")
    assert comp()["pins"]["keys"]==mixed
    call("console.send_remove", route=dry,slot=links[0][0][1])
    assert [p[0] for p in comp()["pins"]["keys"][0]]==[room]
    call("edit.undo")
    assert comp()["pins"]["keys"]==mixed
    call("edit.undo")
    assert comp()["pins"]["keys"]==links
    print("PASS independent Voice and Room key sends, duplicate rejection and preserved send IDs",flush=True)
    call("session.save")
    print("PASS Voice bus → ACE Reverb and independent ACE detector, feedback rejection, PCM, Undo/Redo", flush=True)
