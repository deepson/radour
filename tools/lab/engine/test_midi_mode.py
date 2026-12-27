# SPDX-License-Identifier: GPL-3.0-or-later
"""ROLL-03. Sustained/percussive view plus native filtered audition, no external devices."""
from pathlib import Path
import ctypes as c
import json
import os
import select
import subprocess as sp
import time
import xml.etree.ElementTree as ET


def exercise(call,invoke,view,wait_for,completed,smf,key,click,control,shot,
             app,children,launch,references,width,height):
    assert Path.cwd()==Path("/test") and not Path("/dev/snd").exists()
    assert os.getenv("DISPLAY","").startswith(":") and width==1920
    x=c.CDLL("libX11.so.6")
    xt=c.CDLL("libXtst.so.6")
    x.XOpenDisplay.restype=c.c_void_p
    display=c.c_void_p(x.XOpenDisplay(None))
    assert display
    def tap(x0=220,y0=527,delay=.04):
        xt.XTestFakeMotionEvent(display,-1,x0*2,y0*2,0)
        xt.XTestFakeButtonEvent(display,1,1,0)
        xt.XTestFakeButtonEvent(display,1,0,0)
        x.XFlush(display)
        time.sleep(delay)
    def clips():
        return call("music.snapshot")["clips"]
    original=clips()[0]
    cid=original["id"]
    tid=original["track"]
    def clip():
        return next(c for c in clips() if c["id"]==cid)
    def mode():
        return clip()["note_mode"]
    def export(label):
        call("export.midi",routes=[tid],start=0,end=768000,label=label)
        return smf(completed())
    assert mode()=="sustained"
    notes=[[240,41,420,82,12,33],[1920,61,660,89,12,43],[4320,97,1200,95,12,50]]
    call("music.notes",clip=cid,mode="insert",before=[],after=notes)
    before=clips()
    raw=call("music.source",clip=cid)
    full=export("Sustain")
    key("F8")
    shot("sustained")
    assert view()["piano"]["clip"]==cid
    click(620,168)
    shot("percussion")
    print("RESULT percussion",mode(),view()["notice"],flush=True)
    assert mode()=="percussive"
    assert all(r["note_mode"]=="percussive" for r in clips() if r["track"]==tid)
    assert call("music.source",clip=cid)==raw
    args=dict(clip=cid,before="sustained",after="percussive")
    rev=view()["revision"]
    assert invoke("music.note_mode",**args)["isError"]
    assert view()["revision"]==rev
    assert export("Drums")==full
    click(710,168)
    shot("fit-keys")
    piano=view()["piano"]
    pitches=[r[1] for r in clip()["notes"]]
    print("RESULT fit",piano["fit_notes"],piano["pitch_range"],min(pitches),max(pitches),flush=True)
    assert piano["fit_notes"] and piano["pitch_range"]==[min(pitches),max(pitches)]==[41,97]
    click(710,168)
    assert view()["piano"]["pitch_range"]==[48,72]
    call("edit.undo")
    assert clips()==before
    call("edit.redo")
    assert mode()=="percussive" and call("music.source",clip=cid)==raw
    call("music.note_mode",clip=cid,before="percussive",after="sustained")
    assert clips()==before and export("Back")==full
    call("edit.undo")
    assert mode()=="percussive"
    print("PASS percussive on the whole track, exact used range, undo and identical",len(full),"SMF events",flush=True)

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
    assert reply()=="ready"
    out,=[p for p in sp.check_output(["jack_lsp"],text=True,timeout=5).splitlines() if p.endswith(":Keys/midi_out 1")]
    sp.run(["jack_connect",out,"Trio:monitor"],timeout=5,check=True)
    def presses(start,channel,count=1):
        time.sleep(.25)
        actual=[r[1:] for r in events()[start:] if r[1]>>4 in (8,9)]
        print("RESULT audition",len(actual),actual[:6],actual[-2:],flush=True)
        assert actual==[[144+channel,60,96],[128+channel,60,0]]*count,actual
    before_taps=clips()
    start=len(events())
    rev=view()["revision"]
    click(220,527)
    presses(start,0)
    assert clips()==before_taps and view()["revision"]==rev
    start=len(events())
    for _ in range(16):
        tap()
    presses(start,0,16)
    assert view()["revision"]==rev
    # Change focus immediately, keeping the key release independent of a mouse-up.
    focus=c.c_ulong()
    revert=c.c_int()
    x.XGetInputFocus(display,c.byref(focus),c.byref(revert))
    x.XDefaultRootWindow.restype=c.c_ulong
    root=c.c_ulong(x.XDefaultRootWindow(display))
    x.XCreateSimpleWindow.restype=c.c_ulong
    temp=c.c_ulong(x.XCreateSimpleWindow(display,root,100,100,24,24,0,0,0))
    x.XMapWindow(display,temp)
    x.XFlush(display)
    start=len(events())
    tap(delay=.04)
    x.XSetInputFocus(display,temp,1,0)
    x.XFlush(display)
    presses(start,0)
    x.XSetInputFocus(display,focus,revert,0)
    x.XDestroyWindow(display,temp)
    x.XFlush(display)
    time.sleep(.25)
    call("console.midi_filter",route=tid,source="playback",mode="filter",mask=0)
    start=len(events())
    click(220,527)
    presses(start,0,0)
    call("edit.undo")
    call("console.midi_filter",route=tid,source="playback",mode="force",mask=32768)
    start=len(events())
    tap()
    call("edit.undo")
    presses(start,15)
    assert clips()==before_taps
    print("PASS keyboard NoteOff, repeated strikes, blur, playback filter, forced channel and immediate Undo",flush=True)
    call("transport.seek",frame=0)
    start=len(events())
    call("transport.play",playing=True)
    wait_for(playing=True)
    assert invoke("music.note_mode",clip=cid,before="percussive",after="sustained")["isError"]
    duration=1.84
    time.sleep(duration-.12)
    call("transport.play",playing=False)
    wait_for(playing=False)
    def observed(start):
        time.sleep(.2)
        return [r for r in events()[start:] if r[1] in (140,156)]
    baseline=[]
    def verify(rows,gtk):
        wire=sorted((t-rows[0][0],status,a,b) for t,status,a,b in rows)
        target=[]
        for t,p,l,v,ch,r in notes:
            target.extend([((t-240)*12.5,144+ch,p,v),((t+l-240)*12.5,128+ch,p,r)])
        assert wire==sorted(target),wire
        if gtk:assert wire==baseline
        else:baseline.extend(wire)
        print("PASS note length and release velocities from percussive track over JACK",flush=True)
    verify(observed(start),False)
    call("session.save")
    start=len(events())
    tap()
    tap(width-17,14)
    assert app.wait(timeout=20)==0
    presses(start,0)
    x.XCloseDisplay(display)
    saved,=set(Path("exports").glob("dawlab-*/Studio/Studio.ardour"))-references
    track=ET.parse(saved).find(".//Routes/Route[@id='%s']"%tid)
    assert track.get("note-mode")=="Percussive",track.attrib
    Path("mode.lua").write_text("""
        local function clip()
            for _,c in ipairs(daw.music.snapshot({}).clips) do if c.id=="%s" then return c end end
        end
        assert(clip().note_mode=="percussive")
        daw.music.note_mode({clip=clip().id,before="percussive",after="sustained"})
        assert(clip().note_mode=="sustained")
        daw.edit.undo({})
        assert(clip().note_mode=="percussive")
        return #clip().notes
    """%cid)
    script=sp.Popen(launch[:3]+[str(saved.absolute()),"--live","--lua","/test/mode.lua"],stdout=sp.PIPE,text=True)
    children.append(script)
    assert select.select([script.stdout],[],[],18)[0] and float(script.stdout.readline())==len(original["notes"])+len(notes)
    time.sleep(.4)
    click(width-17,14)
    assert script.wait(timeout=20)==0
    if Path("/gtk").is_dir():
        from runpy import run_path
        run_path("/midi_ensemble.py")["gtk_replay"](saved,children,key,control,click,shot,
            events,observed,verify,track="Keys",duration=duration)
    assert client.communicate("q",timeout=8) and client.returncode==0
    print("PASS immediate close released the last key, saved note mode, Lua round trip",flush=True)
