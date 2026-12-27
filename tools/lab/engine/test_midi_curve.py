# SPDX-License-Identifier: GPL-3.0-or-later
"""MIDI-05. Session interpolation and exact events delivered by Ardour."""
from pathlib import Path
import select
import json
import subprocess as sp
import time
import xml.etree.ElementTree as ET


def exercise(call,invoke,view,wait_for,completed,smf,key,click,control,shot,
             app,children,launch,references,width,height):
    assert Path.cwd()==Path("/test") and not Path("/dev/snd").exists()

    def clips():
        return call("music.snapshot")["clips"]
    original=clips()[0]
    cid=original["id"]
    def clip():
        return next(c for c in clips() if c["id"]==cid)
    def style(kind="cc",number=1,channel=0):
        mode,=[m for k,n,ch,m in clip()["interpolation"] if (k,n,ch)==(kind,number,channel)]
        return mode

    args=dict(clip=cid,kind="cc",number=1,channel=0,before="linear",after="discrete")
    print("RESULT source",original.get("interpolation"),original["cc"],flush=True)
    assert style()=="linear"
    def export(label):
        call("export.midi",routes=[original["track"]],start=0,end=768000,label=label)
        return smf(completed())
    def channel(events):
        return sorted(e for e in events if e[1:3]==(176,1))

    full=export("Linear")
    assert len(channel(full))==339
    rev=view()["revision"]
    for change in (dict(number=0),dict(number=32),dict(channel=14),dict(kind="poly"),dict(before="discrete",after="linear"),dict(number=11)):
        assert invoke("music.interpolation",**dict(args,**change))["isError"],change
    call("transport.play",playing=True)
    wait_for(playing=True)
    assert invoke("music.interpolation",**args)["isError"]
    call("transport.play",playing=False)
    wait_for(playing=False)
    assert view()["revision"]==rev
    call("transport.seek",frame=0)
    key("F8")
    time.sleep(.5)
    click(230,height-121)
    shot("cc-line")
    assert view()["piano"]["lanes"][0]["kind"]=="cc"
    click(230,height-114)
    time.sleep(.3)
    shot("cc-steps")
    print("RESULT mode",clip().get("interpolation"),view()["notice"],flush=True)
    assert style()=="discrete"
    rev=view()["revision"]
    assert invoke("music.interpolation",**args)["isError"]
    assert view()["revision"]==rev
    linked=[c for c in clips() if c["source"]==original["source"]]
    print("RESULT linked",len(linked),flush=True)
    for c in linked:
        assert ["cc",1,0,"discrete"] in c["interpolation"]
    assert clip()["cc"]==original["cc"]
    discrete=export("Steps")
    def owner(e):
        return any(c["start"]<=e[0]<c["start"]+c["length"] for c in linked)
    expected=sorted([(c["start"]+t,176,1,v) for c in linked for t,n,v,ch in c["cc"] if n==1 and ch==0]+
                    [e for e in channel(full) if not owner(e)])
    assert channel(discrete)==expected,(len(channel(discrete)),expected[:4])
    call("edit.undo")
    assert style()=="linear"
    assert export("Back")==full
    call("edit.redo")
    assert style()=="discrete" and export("Replayed")==discrete
    print("PASS CC1 linear and discrete playback, stale and rolling rejection, linked sources and Undo/Redo",flush=True)
    for kind,number in [("pitch",-1),("poly",50),("pressure",-1)]:
        for tick,value in [(480,10),(1440,18)]:
            call("music.expression",clip=cid,channel=4,kind=kind,key=number,tick=tick,
                 value=8192+value if kind=="pitch" else value)
        assert style(kind,number,4)=="discrete"
        call("music.interpolation",clip=cid,channel=4,kind=kind,number=number,before="discrete",after="linear")
        assert style(kind,number,4)=="linear"
    expression=[e for e in export("Pressure") if e[0]<1920 and e[1]&15==4]
    print("RESULT controls",expression[:28],flush=True)
    # For these two points the native linear reader steps every
    # 120 ticks. It holds the first value even before the first point.
    wanted=[]
    for n in range(1,13):
        t=n*120+1
        value=max(10,6+n)
        wanted.extend([(t,164,50,value),(t,212,value),(t,228,value,64)])
    assert sorted(expression)==sorted(wanted),expression
    assert len(linked)==3
    wanted.extend([(0,176,1,32),(3840,176,1,72),(6000,176,1,0)])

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
    start=len(events())
    call("transport.seek",frame=0)
    call("transport.play",playing=True)
    wait_for(playing=True)
    duration=1.84
    time.sleep(duration)
    call("transport.play",playing=False)
    wait_for(playing=False)


    def notes(start):
        time.sleep(.2)
        return [r for r in events()[start:] if r[1] in (164,212,228) or r[1:3]==[176,1]]

    baseline=[]
    def verify(rows,gtk):
        wire=sorted([(t-rows[0][0],status,a,b) for t,status,a,b in rows])
        target=sorted([(tick*12.5,status,data[0],data[1] if len(data)>1 else 0) for tick,status,*data in wanted])
        assert len(wire)==len(target),(len(wire),wire[:5],wire[-3:])
        for actual,ref in zip(wire,target,strict=True):
            assert actual[1:]==ref[1:] and abs(actual[0]-ref[0])<=.5,(actual,ref)
        if gtk:assert wire==baseline
        else:baseline.extend(wire)
        print("PASS 3 discrete CC1 events and 36 linear pressure, poly and pitch events on JACK",flush=True)
    verify(notes(start),False)
    sp.run(["jack_disconnect",out,"Trio:monitor"],timeout=5,check=True)
    call("session.save")
    click(width-17,14)
    assert app.wait(timeout=20)==0
    saved,=set(Path("exports").glob("dawlab-*/Studio/Studio.ardour"))-references
    data=ET.parse(saved)
    overrides=data.findall(".//InterpolationStyle")
    assert any(p.get("parameter")=="midicc-0-1" and p.get("style")=="Discrete" for p in overrides),[p.attrib for p in overrides][:8]
    Path("curve.lua").write_text("""
        local c=daw.music.snapshot({}).clips[1]
        local function style()
            for _,r in ipairs(daw.music.snapshot({}).clips[1].interpolation) do
                if r[1]=="cc" and r[2]==1 and r[3]==0 then return r[4] end
            end
        end
        assert(style()=="discrete")
        daw.music.interpolation({clip=c.id,channel=0,kind="cc",number=1,before="discrete",after="linear"})
        assert(style()=="linear")
        daw.edit.undo({})
        assert(style()=="discrete")
        return #c.cc
    """)
    script=sp.Popen(launch[:3]+[str(saved.absolute()),"--live","--lua","/test/curve.lua"],stdout=sp.PIPE,text=True)
    children.append(script)
    assert select.select([script.stdout],[],[],18)[0] and float(script.stdout.readline())==len(original["cc"])
    time.sleep(.4)
    click(width-17,14)
    assert script.wait(timeout=20)==0
    if Path("/gtk").is_dir():
        from runpy import run_path
        run_path("/midi_ensemble.py")["gtk_replay"](saved,children,key,control,click,shot,
            events,notes,verify,track="Keys",duration=duration)
    assert client.communicate("q",timeout=8) and client.returncode==0
    print("PASS expression lanes, native interpolation in XML, Lua reopen and restoration",flush=True)
