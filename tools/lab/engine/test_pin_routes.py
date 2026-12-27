# SPDX-License-Identifier: GPL-3.0-or-later
"""IO-09, PIN-04/08/09, INST-01. Run via test_live_ui.py --music --pin-routing."""
from pathlib import Path
import array
import hashlib
import shutil
import struct
import subprocess as sp
import sys
import tempfile
import time
import wave
import xml.etree.ElementTree as ET


def prepare(folder):
    sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "music"))
    from kit import KEYS, PADS
    from start import embed, sequence
    # A different MIDI time and signed L/R impulse for each pad. The right
    # impulse also carries a unique delay so an L/R swap cannot go unnoticed.
    events = []
    with tempfile.TemporaryDirectory() as work:
        bank = Path(work)
        for i, (name, note) in enumerate(zip(PADS, KEYS, strict=True)):
            tick = (i+1)*480
            events += [(tick, [0x99, note, 127]), (tick+120, [0x89, note, 64])]
            samples = [0]*64
            samples[0] = 1000*(i+1)
            samples[2*(11+i)+1] = -800*(i+1)
            with wave.open(str(bank / (name+".wav")), "wb") as w:
                w.setparams((2, 2, 48000, 0, "NONE", ""))
                w.writeframes(struct.pack("<64h", *samples))
        embed(folder, bank)
    midi = folder / "interchange/Music/midifiles"
    (midi / "Octet.mid").write_bytes(sequence(events, 7680))
    # Keep unrelated synth notes out of the impulse comparison.
    (midi / "Keys.mid").write_bytes(sequence([], 7680))


def exercise(call, invoke, wait_for, click, control, launch, app, children, width, key):
    assert Path.cwd() == Path("/test") and not Path("/dev/snd").exists()

    def strip(name):
        return next(r for r in call("console.snapshot")["strips"] if r["name"] == name)

    def instrument(name="Octet"):
        return next(p for p in strip(name)["slots"] if p["uri"] == "urn:dawlab:octet")

    def pins():
        return instrument()["pins"]

    def shot(name):
        time.sleep(.65)
        sp.run(["magick", "import", "-window", "root", "/test/"+name+".png"], check=True)

    def revision():
        return call("workspace.status")["revision"]

    def click_edit(x,y):
        # The X11 event can overtake a console snapshot on a busy server.
        # Wait for exactly one acknowledged edit before checking its map.
        old=revision()
        click(x,y)
        wait_for(revision=old+1)

    track = strip("Octet")
    slot = instrument()
    target = dict(route=track["id"], slot=slot["id"])
    initial = pins()
    identity = list(range(16))
    assert slot["instances"] == 1 and slot["midi_in"] == slot["midi_out"] == 1
    assert initial["outgoing"] == [identity] and initial["incoming"] == [[]]
    assert initial["midi"]["incoming"] == [[0]] and initial["midi"]["bypass"]
    assert initial["memory"]==["empty"]*3
    assert len(track["patch"]) == 16 and len({p[1] for p in track["patch"]}) == 8
    print("PASS Octet live MIDI input, implicit bypass and eight stereo destinations", flush=True)

    new = dict(kind="midi", name="Drums", count=1, master=False, channels=1, instrument="octet", at="last", target="")
    assert invoke("console.create_at", **dict(new, kind="track"))["isError"]
    call("console.create_at", **new)
    created = instrument("Drums")
    assert created["pins"] == initial and not strip("Drums")["patch"]
    call("edit.undo")
    call("edit.redo")
    assert instrument("Drums")["id"] == created["id"] and instrument("Drums")["pins"] == initial
    call("edit.undo")
    print("PASS Octet creation, no implicit master or device, Undo/Redo", flush=True)

    # The full drum route cannot shrink to stereo. On the Keys track the
    # automatic mono compressor must follow the synth without moving.
    original = strip("Keys")
    rev = revision()
    assert invoke("console.instrument", **target, instrument="reasonable",outputs=2)["isError"]
    assert strip("Octet") == track and revision() == rev
    # Native channel selectors precede the synth. Its downstream compressor
    # should follow the new output width without changing the selectors.
    for source,mode,mask in [("input","force",32),("playback","filter",32768)]:
        call("console.midi_filter",route=original["id"],source=source,mode=mode,mask=mask)
    filters=dict(input=dict(mode="force",mask=32),playback=dict(mode="filter",mask=32768))
    assert strip("Keys")["midi_filter"]==filters
    call("edit.undo")
    assert strip("Keys")["midi_filter"]["playback"]==original["midi_filter"]["playback"]
    rev=revision()
    for mode,mask in [("force",3),("force",0),("all",1),("filter",-1),("filter",65536)]:
        assert invoke("console.midi_filter",route=original["id"],source="input",mode=mode,mask=mask)["isError"]
    assert revision()==rev
    call("edit.redo")
    assert strip("Keys")["midi_filter"]==filters
    call("console.insert",route=original["id"],uri="urn:ardour:a-comp",post=False)
    before = strip("Keys")
    synth, compressor = before["slots"][:2]
    assert compressor["instances"]==2
    arg = dict(route=original["id"],slot=synth["id"],instrument="octet",outputs=16)
    assert invoke("console.instrument", **dict(arg,outputs=2))["isError"]
    call("console.instrument", **arg)
    changed = strip("Keys")
    assert changed["midi_filter"]==filters
    replacement, adapted = changed["slots"][:2]
    assert replacement["uri"]=="urn:dawlab:octet" and replacement["pins"]==initial
    assert adapted["id"]==compressor["id"] and adapted["instances"]==16
    assert changed["patch"]==original["patch"] and changed["outputs"]==16
    call("edit.undo")
    assert strip("Keys")["slots"]==before["slots"] and strip("Keys")["outputs"]==2
    call("edit.redo")
    assert strip("Keys")["slots"]==changed["slots"]
    # A manual map on an effect after an instrument is not portable to
    # a narrower insert. Keep it until the owner restores the old width.
    comp=dict(route=original["id"],slot=compressor["id"])
    call("console.pin_count",**comp,count=8)
    call("console.pin_map",**comp,type="audio",instances=8,
         incoming=[ch for n in range(8) for ch in (n,-1)],outgoing=list(range(7,-1,-1)),
         thru=[-1]*8+list(range(8,16)))
    call("console.pin_memory",**comp,bank=2,mode="store")
    wide=strip("Keys")["slots"][1]["pins"]
    assert wide["manual"] and wide["memory"][2]=="matching"
    call("console.pin_count",**comp,count=0)
    call("console.pin_default",**comp)
    call("console.instrument", route=original["id"],slot=replacement["id"],instrument="reasonable",outputs=2)
    assert strip("Keys")["patch"]==original["patch"] and strip("Keys")["outputs"]==2
    call("console.pin_default",**comp)
    narrow=strip("Keys")["slots"][1]["pins"]
    assert narrow["outgoing"]==[[0],[1]] and narrow["memory"][2]=="incompatible"
    rev=revision()
    assert invoke("console.pin_memory",**comp,bank=2,mode="recall")["isError"]
    assert revision()==rev and strip("Keys")["slots"][1]["pins"]==narrow
    call("edit.undo")
    call("edit.undo")
    assert strip("Keys")["outputs"]==16
    call("console.pin_memory",**comp,bank=2,mode="recall")
    assert strip("Keys")["slots"][1]["pins"]==wide
    print("PASS 8-copy map survived upstream 16 → 2 → reset → 16, blocked incompatible recall",flush=True)
    for _ in range(10):
        if strip("Keys")["slots"]==original["slots"]:
            break
        call("edit.undo")
    assert strip("Keys")["slots"]==original["slots"]
    assert strip("Keys")["midi_filter"]==filters
    print("PASS replace synth with Octet and back, preserve channel filters, adapt ACE and protect wired stems",flush=True)

    midi = dict(**target, type="midi", path="in", instance=0, pin=0, channel=0)
    call("console.pin_wire", **midi, enabled=False)
    assert pins()["midi"]["incoming"] == [[None]] and pins()["outgoing"] == [identity]
    call("edit.undo")
    assert pins() == initial
    rev = revision()
    assert invoke("console.pin_wire", **dict(midi, path="thru"), enabled=True)["isError"]
    assert invoke("console.pin_wire", **dict(midi, type="audio"), enabled=True)["isError"]
    assert invoke("console.pin_wire", **dict(midi, type="other"), enabled=True)["isError"]
    mapping = dict(**target, type="audio", instances=1, incoming=[], outgoing=identity[::-1], thru=[-1]*16)
    for bad in [dict(instances=2), dict(outgoing=[1]*16), dict(outgoing=[16]+identity[1:]),
                dict(incoming=[0]), dict(thru=[]), dict(thru=[0]+[-1]*15)]:
        assert invoke("console.pin_map", **(mapping | bad))["isError"]
    assert revision() == rev and pins() == initial
    call("edit.redo")
    assert pins()["midi"]["incoming"] == [[None]]
    call("console.pin_wire", **midi, enabled=True)
    assert pins() == initial
    print("PASS rejected maps preserve revision, redo and audio/MIDI independence", flush=True)

    call("workspace.show", page="mixer")
    shot("octet-mixer")
    click(455,203,3)
    shot("octet-menu")
    click(652,243)
    shot("octet-channels")
    assert track["midi_chase"]==dict(enabled=True,available=True)
    click_edit(573,372)
    assert strip("Octet")["midi_chase"]==dict(enabled=False,available=True)
    call("edit.undo")
    assert strip("Octet")["midi_chase"]==track["midi_chase"]
    click_edit(648,295)
    assert strip("Octet")["midi_filter"]["playback"]==dict(mode="filter",mask=32),strip("Octet")["midi_filter"]
    call("edit.undo")
    assert strip("Octet")["midi_filter"]==track["midi_filter"]
    click(40,140)
    click(455,203,3)
    click(706,243)
    shot("octet-wiring")
    control(True, b"Shift_L")
    try:
        click(497,191)
        click_edit(515,191)
    finally:
        control(False, b"Shift_L")
    assert pins()["outgoing"] == [[1,0,*identity[2:]]], pins()
    call("edit.undo")
    assert pins() == initial
    click(426,171)
    shot("octet-midi")
    click(547,65)
    click_edit(547,110)
    assert pins()["midi"]["incoming"] == [[None]], pins()
    # Store an intentionally disconnected MIDI input from GPUI.
    click_edit(480,237)
    assert pins()["memory"]==["matching","empty","empty"], pins()
    call("console.pin_wire", **midi, enabled=True)
    assert pins()["memory"][0]=="ready"
    click_edit(588,237)
    assert pins()["midi"]["incoming"] == [[None]],pins()
    call("edit.undo")
    assert pins()["midi"]["incoming"] == [[0]]
    call("console.pin_memory", **target,bank=0,mode="erase")
    assert pins() == initial
    click(40,140)
    print("PASS GPUI swap and MIDI disconnect match MCP, one Undo each", flush=True)
    call("console.pin_map", **mapping)
    swapped = pins()
    assert swapped["outgoing"] == [identity[::-1]] and swapped["midi"] == initial["midi"]
    assert all(c["pins"] == identity[::-1] for c in call("music.snapshot")["clips"] if c["name"] == "Octet")
    call("console.pin_default", **target)
    assert pins() == initial
    call("edit.undo")
    assert pins() == swapped
    call("edit.redo")
    assert pins() == initial
    call("edit.undo")
    assert pins() == swapped

    # A missing wire, an occupied new destination or an incomplete pair
    # cannot consume the existing redo. Preserve parallel taps on a move.
    def taps():
        return sorted(strip("Octet")["patch"])

    before = taps()
    first, second, third = [before[i][1] for i in (0,2,4)]
    assert before[:2]==[[0,first,0],[1,first,1]]
    pair = {"route":track["id"], "target":second, "out":0, "in":0, "type":"audio",
            "count":2, "mode":"add", "old_target":"", "old_in":0}
    move = dict(pair,mode="replace",old_target=first,target=third)
    extra = [[0,second,0],[1,second,1]]
    after = sorted(before[2:]+extra+[[0,third,0],[1,third,1]])
    call("console.patch_bank", **dict(pair,count=1))
    call("console.patch_bank", **pair)
    assert taps()==sorted(before+extra)
    call("edit.undo")
    assert taps()==sorted(before+extra[:1])
    rev=revision()
    for bad in [dict(move,old_target=second),dict(move,target=second),dict(move,count=3),
                dict(pair,out=15),dict(move,old_in=1)]:
        assert invoke("console.patch_bank", **bad)["isError"],bad
    assert revision()==rev and taps()==sorted(before+extra[:1])
    call("edit.redo")
    call("console.patch_bank", **pair)
    call("console.patch_bank", **move)
    assert taps()==after
    call("edit.undo")
    assert taps()==sorted(before+extra)
    call("edit.redo")
    assert taps()==after
    call("edit.undo")
    print("PASS partial group, stale assignment, preserved redo, fan-out and atomic stereo move",flush=True)

    def bus(b):
        return next(r["name"] for r in call("console.snapshot")["strips"] if r["id"]==b)

    grid = dict(enabled=True,sources="tracks",targets="buses",row=0,column=0)
    info = call("workspace.connections", **grid)["connections"]
    row = info["sources_list"].index("Octet  ·  1")
    a,b = [info["targets_list"].index(bus(t)+"  ·  1") for t in (first,third)]
    def stereo():
        control(True)
        try:
            key("Return",alt=True)
        finally:
            control(False)

    call("workspace.connections", **dict(grid,row=row,column=b))
    rev=revision()
    stereo()
    assert taps()==sorted(before+extra) and revision()==rev
    call("workspace.connections", **dict(grid,row=row,column=a))
    stereo()
    assert call("workspace.status")["connections"]["replace_from"]==dict(
        route=track["id"],out=0,target=first,count=2,**{"in":0})
    for _ in range(abs(b-a)):
        key("Right" if b>a else "Left")
    key("Return")
    assert taps()==sorted(before+extra)
    shot("octet-replace")
    key("Return",alt=True)
    time.sleep(.35)
    assert taps()==after, taps()
    key("Escape")
    call("edit.undo")
    call("console.patch_bank", **dict(pair,mode="remove"))
    assert taps()==before
    print("PASS GPUI ambiguous pair protected, select old and new with Alt then Undo",flush=True)

    # Transient route removal is allowed while rolling. Pins cannot change
    # topology during transport. A feedback request must not affect history.
    out, dest, inp = track["patch"][0]
    patch = {"route":track["id"], "target":dest, "out":out, "in":inp}
    call("transport.play", playing=True)
    wait_for(playing=True)
    for on in (False, True, False, True):
        call("console.patch", **patch, enabled=on)
        links = strip("Octet")["patch"]
        assert ([out, dest, inp] in links) == on and len(links) == 15+int(on)
        assert call("session.status")["playing"]
    call("console.pin_map", **dict(mapping,outgoing=identity))
    assert pins()==initial
    call("edit.undo")
    assert pins()==swapped
    call("edit.redo")
    assert pins()==initial
    call("console.pin_wire", **dict(midi,type="audio",path="out",enabled=False))
    assert pins()["outgoing"]==[[None,*identity[1:]]]
    call("console.pin_map", **mapping)
    assert invoke("console.pin_wire", **midi, enabled=False)["isError"]
    assert invoke("console.pin_default", **target)["isError"] and pins() == swapped
    call("console.patch_bank", **move)
    assert taps()==sorted(before[2:]+[[0,third,0],[1,third,1]])
    call("edit.undo")
    assert taps()==before
    call("edit.redo")
    assert taps()==sorted(before[2:]+[[0,third,0],[1,third,1]])
    assert call("session.status")["playing"]
    call("transport.play", playing=False)
    wait_for(playing=False)
    call("edit.undo")
    assert taps()==before
    print("PASS four rolling repatches, map, disconnect, stereo transfer and blocked topology change",flush=True)

    # Two gain stages on channels 7/8 of the sixteen-channel instrument,
    # leaving seven pairs completely dry. No offline XML wiring edits.
    call("console.insert", route=track["id"], uri="urn:ardour:a-comp", post=False)
    def effect():
        return next(s for s in strip("Octet")["slots"] if s["uri"] == "urn:ardour:a-comp")

    fx = dict(route=track["id"], slot=effect()["id"])
    assert effect()["instances"] == 16 and effect()["inputs"] == effect()["outputs"] == 16
    call("console.pin_count", **fx, count=2)
    through = [*range(6), -1, -1, *range(8,16)]
    call("console.pin_map", **fx, type="audio", instances=2, incoming=[6,-1,7,-1],
         outgoing=[6,7], thru=through)
    wired = effect()["pins"]
    assert wired["thru"] == [None if x == -1 else x for x in through]
    assert wired["outgoing"] == [[6],[7]] and wired["midi"]["bypass"]
    call("console.pin_count", **fx, count=1)
    assert len(effect()["pins"]["outgoing"]) == 1
    call("console.pin_default", **fx)
    call("edit.undo")
    call("edit.undo")
    assert effect()["pins"] == wired
    memory=dict(**fx,bank=1)
    call("console.pin_memory", **memory,mode="store")
    saved_pins=effect()["pins"]
    assert saved_pins==dict(wired,memory=["empty","matching","empty"])
    rev=revision()
    assert invoke("console.pin_memory", **memory,mode="store")["isError"]
    assert invoke("console.pin_memory", **fx,bank=0,mode="recall")["isError"]
    assert revision()==rev and effect()["pins"]==saved_pins
    call("console.pin_count", **fx,count=1)
    call("console.pin_default", **fx)
    reset=effect()["pins"]
    assert reset["memory"][1]=="ready"
    call("console.pin_memory", **memory,mode="replace")
    assert effect()["pins"]["memory"][1]=="matching"
    call("edit.undo")
    assert effect()["pins"]==reset
    call("console.pin_memory", **memory,mode="recall")
    assert effect()["pins"]==saved_pins
    call("edit.undo")
    assert effect()["pins"]==reset
    call("edit.redo")
    assert effect()["pins"]==saved_pins
    call("console.pin_sidechain", **fx,enabled=True)
    incompatible=effect()["pins"]
    assert incompatible["memory"][1]=="incompatible"
    rev=revision()
    assert invoke("console.pin_memory", **memory,mode="recall")["isError"]
    assert effect()["pins"]==incompatible and rev==revision()
    call("edit.undo")
    assert effect()["pins"]==saved_pins
    print("PASS typed pin memory, protected overwrite, incompatible topology, restoration and redo",flush=True)
    for label, value in [("ratio",1.),("makeup",6.)]:
        port = next(p for p in effect()["controls"] if label in p["label"].lower())
        call("console.value", **fx, index=port["index"], value=value)
    assert pins() == swapped
    print("PASS 16 → 2 → 1 instances, restored two copies and 14 thru channels", flush=True)
    stems = [r for r in call("console.snapshot")["strips"] if r["id"] in {p[1] for p in track["patch"]}]
    assert len(stems)==8
    call("export.start", label="Stems", start=0, end=768000, format="wav", bits=32, normalize=False,
         peak=-1., dither=False, routes=[s["id"] for s in stems])
    for _ in range(500):
        job = call("session.status")["export"]
        if job and job["state"]!="running":
            break
        time.sleep(.075)
    assert job["state"]=="finished" and len(job["files"])==8, job
    print("PASS native eight-bus stem export", job["files"], flush=True)
    call("console.pin_default", **target)
    call("console.pin_map", **mapping)
    click(width-17,14)
    assert app.wait(timeout=20) == 0
    saved, = Path("exports").glob("dawlab-*/Music/Music.ardour")
    Path("routing.lua").write_text("""
        local a = {route="%s",slot="%s"}
        local function read()
            for _,r in ipairs(daw.console.snapshot({}).strips) do
                for _,p in ipairs(r.slots) do
                    if p.id==a.slot then return p.pins end
                end
            end
        end
        local function check()
            local m=read()
            assert(m.midi.bypass and m.midi.incoming[1][1]==0)
            for i=1,16 do assert(m.outgoing[1][i]==16-i) end
        end
        check()
        local found=false
        local channels=false
        for _,r in ipairs(daw.console.snapshot({}).strips) do
            if r.name=="Keys" then
                local f=r.midi_filter
                assert(f.input.mode=="force" and f.input.mask==32)
                assert(f.playback.mode=="filter" and f.playback.mask==32768)
                daw.console.midi_filter({route=r.id,source="input",mode="all",mask=65535})
                daw.console.midi_filter({route=r.id,source="input",mode="force",mask=32})
                channels=true
            end
            if r.id==a.route then
                for _,p in ipairs(r.slots) do
                    if p.uri=="urn:ardour:a-comp" then
                        assert(p.instances==2 and p.pins.midi.bypass and p.pins.memory[2]=="matching")
                        daw.console.pin_default({route=r.id,slot=p.id})
                        daw.console.pin_memory({route=r.id,slot=p.id,bank=1,mode="recall"})
                        assert(p.pins.thru[1]==0 and p.pins.thru[16]==15)
                        assert(p.pins.outgoing[1][1]==6 and p.pins.outgoing[2][1]==7)
                        found=true
                    end
                end
            end
        end
        assert(found and channels)
        daw.console.pin_default(a)
        assert(read().outgoing[1][1]==0)
        local m={route=a.route,slot=a.slot,type="audio",instances=1,incoming={},outgoing={},thru={}}
        for i=1,16 do m.outgoing[i]=16-i m.thru[i]=-1 end
        daw.console.pin_map(m)
        check()
        return 16
    """ % (track["id"],slot["id"]))
    script = sp.Popen(launch[:2]+["--ardour", str(saved.absolute()), "--live", "--lua", "/test/routing.lua"],
                      stdout=sp.PIPE, text=True)
    children.append(script)
    assert float(script.stdout.readline()) == 16
    time.sleep(.65)
    click(width-17,14)
    assert script.wait(timeout=20) == 0
    print("PASS immediate close after map, Lua reopen, reset and identical mapping", flush=True)


def verify(report, host):
    """Render independent copies of both MCP and Lua saves. No XML map edits."""
    sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
    from test_pcm import run, payload, STUDIO_BIN
    sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "music"))
    from kit import PADS
    saved = list(report.glob("dawlab-*/Music/Music.ardour"))
    assert len(saved) == 2

    def export(file, stock, bypass=False):
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            folder = shutil.copytree(file.parent, root / "Music")
            if bypass:
                tree = ET.parse(folder / "Music.ardour")
                tree.find('Routes/Route[@name="Octet"]/Processor[@unique-id="urn:ardour:a-comp"]').set("active","0")
                tree.write(folder / "Music.ardour", encoding="utf-8")
            target = root / "render.wav"
            if stock:
                run(root/"profile", "/usr/bin/ardour9-export", "-s","48000","-b","float","-o",target,folder,
                    "Music",lv2=str(host/"lv2")+":/usr/lib/ardour9/LV2")
            else:
                from render import export as render
                render(host,STUDIO_BIN.parent,folder/"Music.ardour",target)
            return payload(target,"float",768000)

    baseline = export(saved[0], True)
    assert baseline == export(saved[0], False) == export(saved[1], True) == export(saved[1], False)
    print("PASS MCP, Lua and stock float PCM", hashlib.sha256(baseline).hexdigest(), flush=True)
    model = array.array("f",export(saved[0],False,bypass=True))
    for bar in range(8):
        at = bar*96000 + 5*6000
        for frame,ch in [(at,1),(at+15,0)]:
            model[frame*2+ch] *= 10**(6/20)
    error = max(abs(a-b) for a,b in zip(model,array.array("f",baseline),strict=True))
    assert error < 1e-5, error
    print("PASS measured 6 dB on pair 4 only, 14 channels unchanged, max error", error, flush=True)
    for bus, name in enumerate(PADS):
        pad = 7-bus
        waves = list(report.glob("dawlab-*/Music/export/Stems/*-"+name+".wav"))
        assert waves, name
        samples = array.array("f",payload(waves[0],"float",768000))
        hits = [(i//2,i%2,x) for i,x in enumerate(samples) if abs(x)>1e-6]
        expected = []
        for bar in range(8):
            at = bar*96000 + (pad+1)*6000
            expected += [(at,1,1), (at+11+pad,0,-1)]
        assert [(i,ch,1 if x>0 else -1) for i,ch,x in hits] == expected, (name, hits[:5], expected[:5])
        print("PASS",name,"receives only",PADS[pad],"with L/R swapped",flush=True)
