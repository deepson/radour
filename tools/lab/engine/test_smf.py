# SPDX-License-Identifier: GPL-3.0-or-later
"""MIDI-09. Independent SMF reader and writer, no shared code with Radour."""
from pathlib import Path
import struct
import time
import select
import subprocess as sp
import xml.etree.ElementTree as ET


def prepare(path):
    tree=ET.parse(path)
    timeline=tree.find("TempoMap")
    assert timeline.get("superclocks-per-second")=="282240000"
    # Studio starts at 120, 4/4. The second bar is 100, 3/4.
    point=dict(sclock="564480000",quarters="4:0",bbt="2|1|0")
    previous=timeline.find("Tempos/Tempo")
    timeline.find("Tempos").append(ET.Element("Tempo",dict(previous.attrib,**point,npm="100",enpm="100")))
    timeline.find("Meters").append(ET.Element("Meter",dict(point,**{"note-value":"4","divisions-per-bar":"3"})))
    tree.write(path,encoding="utf-8",xml_declaration=True)


def var(value):
    out=[value&127]
    while value>127:
        value>>=7
        out.insert(0,(value&127)|128)
    return bytes(out)


def write(ppqn,parts):
    out=b"MThd"+struct.pack(">IHHH",6,int(len(parts)>1),len(parts),ppqn)
    for events in parts:
        data=b""
        prev=0
        for tick,message in events:
            data+=var(tick-prev)+bytes(message)
            prev=tick
        data+=var(8*ppqn-prev)+b"\xff\x2f\0"
        out+=b"MTrk"+struct.pack(">I",len(data))+data
    return out


def read(path,kind,ppqn,tracks):
    data=path.read_bytes()
    assert data[:14]==b"MThd"+struct.pack(">IHHH",6,kind,tracks,ppqn),data[:14]
    i=14
    def vlq():
        nonlocal i
        n=0
        for _ in range(4):
            ch=data[i]
            i+=1
            n=n*128+(ch&127)
            if ch<128:return n
        raise AssertionError("invalid VLQ")
    result=[]
    for _ in range(tracks):
        assert data[i:i+4]==b"MTrk"
        end=i+8+int.from_bytes(data[i+4:i+8],"big")
        i+=8
        events=[]
        tick=0
        while i<end:
            tick+=vlq()
            cmd=data[i]
            i+=1
            if cmd==255:
                code=data[i]
                i+=1
                n=vlq()
                events.append((tick,cmd,code,*data[i:i+n]))
                i+=n
            else:
                assert 128<=cmd<240
                n=1 if 192<=cmd<224 else 2
                events.append((tick,cmd,*data[i:i+n]))
                i+=n
        assert i==end and events[-1][1:]==(255,47)
        result.append(events)
    assert i==len(data)
    return result


def exercise(call,invoke,key,view,wait_view,children,click,width,app,launch,references,shot,control):
    assert Path.cwd()==Path("/test") and not Path("/dev/snd").exists()
    path,=set(Path("exports").glob("dawlab-*/Studio/Studio.ardour"))-references
    folder=path.parent/"Import"
    folder.mkdir()
    # Deliberately different from the active session map.
    def tempo(n):
        return [(0,[255,81,3,9,39,192]),(0,[255,88,4,5,3,24,8]),
                (n*5//2,[255,81,3,7,161,32]),(n*5//2,[255,88,4,7,3,24,8])]
    def notes(n,ch,pitch):
        return [(n//2,[144+ch,pitch,94]),(n,[128+ch,pitch,27]),
                (4*n+n//2,[144+ch,pitch+1,108]),(6*n,[128+ch,pitch+1,49])]
    a,b="01-Single.mid","02-Multiple.mid"
    parts=[notes(96,2,42),notes(1001,8,56),notes(1001,15,68)]
    (folder/a).write_bytes(write(96,[sorted(tempo(96)+parts[0])]))
    (folder/b).write_bytes(write(1001,[tempo(1001),parts[1],parts[2]]))
    before=call("music.snapshot")
    original=[r["id"] for r in before["console"]]
    print("RESULT session tempo",before["tempos"],flush=True)
    assert len(before["tempos"])==2 and before["tempos"][1]["frame"]==96000
    control(True);key("i");control(False)
    dlg=wait_view(lambda v: "96 PPQN" in (v["import_dialog"] or {}).get("summary",""))["import_dialog"]
    print("RESULT import",dlg["summary"],flush=True)
    assert "5/8" in dlg["summary"] and "100.0" in dlg["summary"]
    shot("smf-import")
    key("Escape")
    call("clip.import_midi",files=[a,b],instrument="none",track="new",at=0,split=False)
    m=call("music.snapshot")
    assert m["tempos"]==before["tempos"] and m["meter"]==[4,4]
    tracks=sorted((c for c in m["clips"] if c["track"] not in original),key=lambda c:c["notes"][0][1])
    print("RESULT imported",[c["notes"] for c in tracks],flush=True)
    assert len(tracks)==3
    for i,clip in enumerate(tracks):
        resolution=96 if i==0 else 1001
        for note,begin,release in zip(clip["notes"],parts[i][::2],parts[i][1::2],strict=True):
            tick,pitch,length,attack,ch,off=note
            assert [144+ch,pitch,attack]==begin[1] and [128+ch,pitch,off]==release[1]
            assert abs(tick-begin[0]*1920/resolution)<=1
            assert abs(tick+length-release[0]*1920/resolution)<=1
    ids=[c["track"] for c in tracks]
    notes={c["track"]:c["notes"] for c in tracks}
    names={r["id"]:r["name"] for r in m["console"]}
    call("edit.undo")
    assert call("music.snapshot")["clips"]==before["clips"]
    call("edit.redo")
    print("PASS mixed type 0/1 import, 96 and 1001 PPQN, session tempo retained, undo and redo",flush=True)
    call("workspace.select",route=ids[0])
    click(22,39)
    click(104,315)
    key("Tab")
    click(799,410)
    click(957,410)
    gui=view()["export_dialog"]["plan"]
    assert gui["smf_type"]==0 and gui["ppqn"]==480,gui
    click(846,410)
    click(1029,410)
    shot("smf-format")
    gui=view()["export_dialog"]["plan"]
    assert gui["smf_type"]==1 and gui["ppqn"]==1920 and sorted(gui["routes"])==sorted(ids),gui

    def complete():
        end=time.monotonic()+25
        while time.monotonic()<end:
            job=call("session.status")["export"]
            if job["state"]!="running":break
            time.sleep(.075)
        assert job["state"]=="finished",job
        name,=job["files"]
        return path.parent/"export"/job["folder"]/name
    def verify(dest,kind,n,ports,origin=0,end=15360):
        tracks=read(dest,kind,n,1+kind*len(ports))
        def q(t):
            return ((t-origin)*n+960)//1920
        for t in tracks:assert t[-1]==(q(end),255,47),t[-1]
        conductor=[(0,255,81,7,161,32),(0,255,88,4,2,24,8),(q(7680),255,81,9,39,192),(q(7680),255,88,3,2,24,8)]
        if origin>=7680:
            conductor=[(0,255,81,9,39,192),(0,255,88,3,2,24,8)]
        assert [e for e in tracks[0][:-1] if e[1]==255]==conductor,tracks[0]
        all_events=[]
        for i,rid in enumerate(ports):
            desired=[]
            for tick,pitch,length,attack,ch,release in notes[rid]:
                if origin<=tick<end:
                    desired.extend([(tick,144+ch,pitch,attack),(min(tick+length,end),128+ch,pitch,release)])
            if kind:
                expected=[(0,255,3,*names[rid].encode())]+[(q(t),*data) for t,*data in desired]
                assert tracks[i+1][:-1]==expected,(tracks[i+1],expected)
            all_events.extend(desired)
        if not kind:
            ordered=sorted(all_events,key=lambda e:e[0])
            assert [e for e in tracks[0] if e[1]!=255]==[(q(t),*data) for t,*data in ordered],tracks
        print("PASS file",dest.name,kind,n,len(all_events),"messages, release velocities, time and meter",flush=True)

    key("Return")
    time.sleep(.5)
    applied=complete()
    verify(applied,1,1920,gui["routes"],end=52480)
    key("Escape")
    plan=dict(start=0,end=211200,routes=ids,label="Band",smf_type=1,ppqn=1001)
    for bad in (dict(ppqn=0),dict(ppqn=32768),dict(smf_type=2),dict(routes=[]),dict(routes=[ids[0],ids[0]])):
        assert invoke("export.smf",**dict(plan,**bad))["isError"],bad
    for kind,n in [(1,1001),(0,96),(1,1920)]:
        call("export.smf",**dict(plan,ppqn=n,smf_type=kind))
        dest=complete()
        verify(dest,kind,n,ids)
    call("export.smf",**dict(plan,start=103200,end=182400,routes=ids[::-1],ppqn=480))
    verify(complete(),1,480,ids[::-1],8160,13440)
    call("export.smf",**dict(plan,label="Same",end=768000,routes=gui["routes"],ppqn=1920))
    assert complete().read_bytes()==applied.read_bytes()
    (folder/"Round.mid").write_bytes(dest.read_bytes())
    original={r["id"] for r in m["console"]}
    call("clip.import_midi",files=["Round.mid"],instrument="none",track="new",at=0,split=False)
    again=call("music.snapshot")
    rebuilt=sorted(c["notes"] for c in again["clips"] if c["track"] not in original)
    assert rebuilt==sorted(notes.values()),(rebuilt,notes)
    assert again["tempos"]==m["tempos"]
    call("edit.undo")
    call("session.save")
    click(width-17,14)
    assert app.wait(timeout=20)==0
    Path("smf.lua").write_text("""
        local job=daw.export.smf({start=0,["end"]=211200,label="Again",routes={"%s","%s","%s"},smf_type=1,ppqn=1920})
        assert(job.export.state=="running")
        return job.export.total
    """ % tuple(ids))
    script=sp.Popen(launch[:3]+[str(path.absolute()),"--live","--lua","/test/smf.lua"],stdout=sp.PIPE,text=True)
    children.append(script)
    assert select.select([script.stdout],[],[],20)[0] and float(script.stdout.readline())==211200
    limit=time.monotonic()+20
    while not (output:=list(Path("exports").glob("dawlab-*/Studio/export/Again/*.mid"))):
        assert time.monotonic()<limit
        time.sleep(.1)
    assert len(output)==1 and output[0].read_bytes()==dest.read_bytes()
    time.sleep(.4)
    click(width-17,14)
    assert script.wait(timeout=20)==0
    print("PASS independent SMF parser, re-import, session policy and byte-identical GUI/MCP and Lua/MCP",flush=True)
