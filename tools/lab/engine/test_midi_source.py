# SPDX-License-Identifier: GPL-3.0-or-later
"""ROLL-10. Source vs region, wire playback and a fresh GTK instance."""
from pathlib import Path
import json
import select
import subprocess as sp
import time


def exercise(call,invoke,view,wait_for,completed,smf,key,click,control,shot,
             app,children,launch,references,width,height):
    assert Path.cwd()==Path("/test") and not Path("/dev/snd").exists()

    def clips():
        return call("music.snapshot")["clips"]
    original=clips()[0]
    cid=original["id"]
    def clip():
        return next(c for c in clips() if c["id"]==cid)
    def source():
        return call("music.source",clip=cid)
    def editor():
        return view()["piano"]["source"]
    def export(label):
        call("export.midi",routes=[original["track"]],start=0,end=768000,label=label)
        return smf(completed())
    def change(src,edges):
        return dict(clip=src["clip"],source=src["source"],start=src["start"],before=src["bounds"],after=edges)

    # The left edge includes 1920 but not the note ending on 1919.
    # A note starting exactly on 5760 belongs outside the right edge.
    notes=[[tick,80+i,length,55+i,12,31+i] for i,(tick,length) in enumerate(
        [(240,240),(1918,1),(1920,360),(2640,480),(4560,480),(5520,238),(5760,240),(7200,240)])]
    call("music.notes",clip=cid,mode="insert",before=[],after=notes)
    for tick in (960,3840,6480):
        call("music.expression",clip=cid,tick=tick,kind="pitch",key=-1,channel=12,value=8192+tick//240)
        call("music.expression",clip=cid,tick=tick+120,kind="pressure",key=-1,channel=12,value=tick//240)
        call("music.expression",clip=cid,tick=tick+240,kind="poly",key=84,channel=12,value=tick//240+12)
        call("music.program",clip=cid,tick=tick+360,channel=12,bank_msb=2,bank_lsb=13,program=tick//240)
    before=clips()
    raw=source()
    print("RESULT source",raw["bounds"],raw["start"],raw["duration"],raw["allowed"],len(raw["notes"]),raw["events"][:12],flush=True)
    assert raw["bounds"]==[0,7680] and raw["start"]==0 and raw["source"]==original["source"]
    assert raw["notes"]==clip()["notes"] and [n for n in raw["notes"] if n[4]==12]==notes
    for tick in (960,3840,6480):
        assert [tick,"pitch",-1,8192+tick//240,12] in raw["events"]
        assert [tick+120,"pressure",-1,tick//240,12] in raw["events"]
        assert [tick+240,"poly",84,tick//240+12,12] in raw["events"]
        assert [tick+360,"program",269,tick//240,12] in raw["events"]
    full=export("FullSource")
    edges=[1920,5760]
    args=change(raw,edges)
    rev=view()["revision"]
    assert invoke("music.source",clip="404")["isError"]
    for bad in (dict(start=1),dict(before=[1,7680]),dict(source="404"),dict(after=[0,raw["allowed"][1]+1]),
                dict(after=[50,50]),dict(after=[70,50])):
        assert invoke("music.crop",**dict(args,**bad))["isError"],bad
    call("transport.play",playing=True)
    wait_for(playing=True)
    assert invoke("music.source",clip=cid)["isError"]
    assert invoke("music.crop",**args)["isError"]
    call("transport.play",playing=False)
    wait_for(playing=False)
    assert view()["revision"]==rev and source()==raw and clips()==before
    call("transport.seek",frame=0)
    call("music.flag",clip=cid,flag="position_locked",enabled=True)
    assert invoke("music.crop",**args)["isError"] and source()==raw
    call("edit.undo")
    key("F8")
    shot("source-before")
    click(548,168)
    shot("source-editor")
    print("RESULT editor",editor(),view()["notice"],flush=True)
    assert editor()["clip"]==cid and editor()["draft"]==[0,7680]
    def grid(step,button=1):
        click(round(100+(width-100)*step/16),480,button)
    grid(4)
    grid(12,3)
    print("RESULT boundaries",editor(),flush=True)
    assert editor()["draft"]==edges
    key("Right",shift=True)
    assert editor()["draft"]==[1920,5761]
    key("Left",shift=True)
    shot("source-draft")
    assert editor()["draft"]==edges and clips()==before
    key("Return")
    shot("source-applied")
    reduced=source()
    print("RESULT crop",reduced["bounds"],reduced["start"],view()["notice"],flush=True)
    assert reduced["bounds"]==edges and reduced["start"]==1920
    assert (clip()["frame"],clip()["end_frame"],clip()["offset"],clip()["length"])==(24000,72000,1920,3840)
    assert reduced["notes"]==raw["notes"] and reduced["events"]==raw["events"]
    assert clip()["notes"]==[[t-1920,*rest] for t,*rest in raw["notes"] if 1920<=t<5760]
    after=clips()
    assert [c for c in before if c["id"]!=cid]==[c for c in after if c["id"]!=cid]
    assert not invoke("music.source",clip=cid)["isError"]
    assert invoke("music.crop",**args)["isError"]
    actual=export("Window")
    wire=[e for e in actual if e[0]<7680 and e[1]&15==12]
    print("RESULT window events",wire,flush=True)
    want=sorted(e for e in full if 1920<=e[0]<5760 and e[1]&15==12)
    assert sorted(wire)==want,(wire,want)
    assert [e for e in full if e[0]>=7680]==[e for e in actual if e[0]>=7680]
    call("edit.undo")
    assert source()==raw and clips()==before and export("Expanded")==full
    call("edit.redo")
    assert source()==reduced and clips()==after and export("Recropped")==actual
    print("PASS one-step two-edge trim, linked regions unchanged, original source retained, exact MIDI export on undo and redo",flush=True)
    click(548,168)
    shot("source-hidden")
    assert editor()["draft"]==edges
    grid(1)
    print("RESULT old",editor(),view()["revision"],flush=True)
    call("edit.undo")
    key("Return")
    time.sleep(.4)
    print("RESULT stale return",editor(),view()["revision"],view()["notice"],flush=True)
    assert source()==raw and clips()==before
    assert editor()["draft"]==[480,5760]
    key("Escape")
    assert editor() is None
    call("edit.redo")
    call("music.crop",**change(reduced,[0,7680]))
    assert clips()==before and source()==raw
    call("edit.undo")
    assert clips()==after
    call("music.crop",**change(reduced,[1918,1919]))
    assert clip()["length"]==1 and clip()["notes"]==[[0,81,1,56,12,32]]
    call("edit.undo")
    assert clips()==after and source()==reduced
    print("PASS stale UI prevented, exact expansion, one tick retained and undo",flush=True)

    # A fork of a trimmed region must carry what is behind both edges,
    # even when one of the hidden notes lasts a single tick.
    call("music.transfer",clip=cid,track=original["track"],at=120000,mode="fork")
    fork,=[c for c in clips() if c["id"] not in {item["id"] for item in after}]
    forkid=fork["id"]
    def detached():
        return call("music.source",clip=forkid)
    assert fork["source"]!=raw["source"] and fork["offset"]==1920 and fork["length"]==3840
    forkdata=detached()
    print("RESULT forked",forkdata["bounds"],forkdata["duration"],len(forkdata["notes"]),len(forkdata["events"]),flush=True)
    assert forkdata["notes"]==raw["notes"] and forkdata["events"]==raw["events"]
    old=next(r for r in fork["notes"] if r[4]==12)
    new=[*old[:3],99,*old[4:]]
    call("music.notes",clip=forkid,mode="change",before=[old],after=[new])
    assert source()==reduced
    assert [new[0]+1920,*new[1:]] in detached()["notes"]
    call("music.crop",**change(forkdata,[0,7680]))
    assert detached()["bounds"]==[0,7680] and source()==reduced
    forked=clips()
    assert [c for c in forked if c["id"]!=forkid]==after
    separate=export("Separate")
    assert (9600,156,82,99) in separate and (1920,156,82,57) in separate
    for _ in range(3):call("edit.undo")
    assert clips()==after
    for _ in range(3):call("edit.redo")
    assert clips()==forked and export("SeparateAgain")==separate
    for _ in range(3):call("edit.undo")
    assert clips()==after and source()==reduced
    print("PASS independent cropped fork, hidden notes and controllers, separate edit, expansion and 3 x Undo/Redo",flush=True)

    client=sp.Popen(["/trio"],stdin=sp.PIPE,stdout=sp.PIPE,text=True)
    children.append(client)

    def reply():
        assert select.select([client.stdout],[],[],5)[0]
        return client.stdout.readline().strip()

    def events():
        client.stdin.write("p")
        client.stdin.flush()
        sent,*rows=json.loads(reply())
        assert not sent
        return rows

    def observed(start):
        time.sleep(.2)
        rows=[r for r in events()[start:] if r[1]&15==12]
        # At stop Ardour resets the pedal and sends channel mode messages.
        resets=[r for r in rows if r[1:]==[188,64,0] or r[1]==188 and r[2]>=120]
        assert rows and all(r[0]-rows[0][0]>=48000 for r in resets),resets
        print("RESULT stop",len(resets),"reset messages after playback",flush=True)
        return [r for r in rows if r not in resets]
    baseline=[]
    def verify(rows,gtk):
        received=sorted((t-rows[0][0],status,a,b) for t,status,a,b in rows)
        target=sorted(((tick-1920)*12.5,status,data[0],data[1] if len(data)>1 else 0)
                      for tick,status,*data in want)
        print("RESULT GTK" if gtk else "RESULT GPUI",received,flush=True)
        assert len(received)==len(target),(received,target)
        for actual,ref in zip(received,target,strict=True):
            assert actual[1:]==ref[1:] and abs(actual[0]-ref[0])<=.5,(actual,ref)
        if gtk:assert received==baseline
        else:baseline.extend(received)
        print("PASS exact wire playback of",len(target),"events inside the cut",flush=True)
    assert reply()=="ready"
    out,=[p for p in sp.check_output(["jack_lsp"],text=True,timeout=5).splitlines() if p.endswith(":Keys/midi_out 1")]
    sp.run(["jack_connect",out,"Trio:monitor"],timeout=5,check=True)
    call("transport.seek",frame=0)
    start=len(events())
    call("transport.play",playing=True)
    wait_for(playing=True)
    duration=1.82
    time.sleep(duration)
    call("transport.play",playing=False)
    wait_for(playing=False)
    verify(observed(start),False)
    sp.run(["jack_disconnect",out,"Trio:monitor"],timeout=5,check=True)
    call("session.save")
    click(width-17,14)
    assert app.wait(timeout=20)==0
    saved,=set(Path("exports").glob("dawlab-*/Studio/Studio.ardour"))-references
    Path("source.lua").write_text("""
        local function src() return daw.music.source({clip="%s"}) end
        local c=src()
        assert(c.bounds[1]==1920 and c.bounds[2]==5760 and #c.notes==%d and #c.events==%d)
        daw.music.crop({clip=c.clip,source=c.source,start=c.start,before=c.bounds,after={0,7680}})
        assert(src().bounds[1]==0 and src().bounds[2]==7680)
        daw.edit.undo({})
        assert(src().bounds[1]==1920 and src().bounds[2]==5760)
        return #c.notes
    """%(cid,len(raw["notes"]),len(raw["events"])))
    script=sp.Popen(launch[:3]+[str(saved.absolute()),"--live","--lua","/test/source.lua"],stdout=sp.PIPE,text=True)
    children.append(script)
    assert select.select([script.stdout],[],[],18)[0] and float(script.stdout.readline())==len(raw["notes"])
    time.sleep(.5)
    click(width-17,14)
    assert script.wait(timeout=20)==0
    if Path("/gtk").is_dir():
        from runpy import run_path
        run_path("/midi_ensemble.py")["gtk_replay"](saved,children,key,control,click,shot,
            events,observed,verify,track="Keys",duration=duration)
    assert client.communicate("q",timeout=8) and client.returncode==0
    print("PASS saved source, Lua reopen and expansion without modifying the source",flush=True)
