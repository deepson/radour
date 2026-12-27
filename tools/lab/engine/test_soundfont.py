# SPDX-License-Identifier: GPL-3.0-or-later
"""Two mathematical test tones in a minimal, self-contained SoundFont 2.01."""
import ctypes as c
import math
import json
import os
from pathlib import Path
import select
import shutil
import subprocess as sp
import time
import xml.etree.ElementTree as ET
from struct import pack


def soundfont(reverse=False):
    def chunk(tag, data):
        return tag.encode()+pack("<I",len(data))+data+bytes(len(data)%2)
    def table(tag, pattern, rows):
        return chunk(tag,b"".join(pack("<"+pattern,*row) for row in rows))
    info=chunk("LIST",b"INFO"+chunk("ifil",pack("<HH",2,1))+chunk("isng",b"EMU8000\0")+chunk("INAM",b"LabTest\0"))
    samples=[]
    headers=[]
    for freq in (300,900):
        i=len(samples)
        samples.extend(round(16000*math.sin(2*math.pi*freq*j/48000)) for j in range(4800))
        headers.append((f"Test{freq}".encode(),i,i+4800,i+160,i+4640,48000,60,0,0,1))
        samples.extend([0]*46)
    data=chunk("LIST",b"sdta"+chunk("smpl",pack(f"<{len(samples)}h",*samples)))
    presets=[(bank,program) for bank in (0,1,128) for program in (0,1)]
    count=len(presets)
    ph=[(f"T{b}-{p}".encode(),p,b,i,0,0,0) for i,(b,p) in enumerate(presets)]
    return chunk("RIFF",b"sfbk"+info+data+chunk("LIST",b"pdta"+
        table("phdr","20sHHHIII",ph+[(b"EOP",0,0,count,0,0,0)])+
        table("pbag","HH",[(i,0) for i in range(count+1)])+
        chunk("pmod",bytes(10))+
        table("pgen","HH",[(41,(p+b+reverse)%2) for b,p in presets]+[(0,0)])+
        table("inst","20sH",[(b"PulseA",0),(b"PulseB",1),(b"EOI",2)])+
        table("ibag","HH",[(0,0),(2,0),(4,0)])+
        chunk("imod",bytes(10))+
        table("igen","HH",[(54,1),(53,0),(54,1),(53,1),(0,0)])+
        table("shdr","20sIIIIIBbHH",headers+[(b"EOS",0,0,0,0,0,0,0,0,1)])))


def exercise(call,invoke,key,view,wait_view,wait_for,children,click,width,app,launch,references,shot,reopen,control):
    assert Path.cwd()==Path("/test") and not Path("/dev/snd").exists()
    path,=set(Path("exports").glob("dawlab-*/Studio/Studio.ardour"))-references
    folder=path.parent/"Import"
    folder.mkdir(exist_ok=True)
    (folder/"Lab.sf2").write_bytes(soundfont())
    (folder/"Bad.sf2").write_bytes(bytes(1024))
    (folder/"Other.sf2").write_bytes(soundfont(True))

    def strip():
        return next(r for r in call("console.snapshot")["strips"] if r["name"]=="Keys")
    def slot():
        return next(s for s in strip()["slots"] if s["kind"]=="instrument")

    before=slot()
    print("RESULT synth",before["uri"],strip()["id"],flush=True)
    tid=strip()["id"]
    args=dict(route=tid,slot=before["id"])
    rev=view()["revision"]
    for bad in ("../Lab.sf2","/tmp/Lab.sf2","Bad.sf2","Missing.sf2"):
        assert invoke("console.soundfont",file=bad,**args)["isError"],bad
        assert slot()["id"]==before["id"] and view()["revision"]==rev
    call("console.soundfont",file="Lab.sf2",**args)
    first=slot()
    print("RESULT loaded",first["uri"],first.get("soundfont"),flush=True)
    assert first["uri"]=="urn:ardour:a-fluidsynth" and first["soundfont"]=="Lab.sf2"
    assert "Lab.sf2" in call("music.snapshot")["soundfonts"]
    call("edit.undo")
    assert slot()["id"]==before["id"]
    call("edit.redo")
    assert slot()["id"]==first["id"] and slot()["soundfont"]=="Lab.sf2"
    call("console.instrument",route=tid,slot=first["id"],instrument="reasonable",outputs=2)
    assert slot()["uri"]==before["uri"]
    call("edit.undo")
    assert slot()["id"]==first["id"]
    key("F4")
    wait_view(lambda v: v["layout"]["page"]=="mixer")
    click(894,204,3)
    shot("fluid-menu")
    click(968,320)
    wait_view(lambda v: not v["busy"])
    assert slot()["soundfont"]=="Other.sf2",slot().get("soundfont")
    call("edit.undo")
    assert slot()["soundfont"]=="Lab.sf2" and slot()["id"]==first["id"]
    assert not first["soundfont_missing"]
    # A formally correct RIFF header alone must not replace a working synth.
    broken=soundfont()
    (folder/"Z-broken.sf2").write_bytes(broken[:12]+bytes(len(broken)-12))
    banks=set(path.parent.glob("plugins/*/state1/Bank.sf2"))
    rev=view()["revision"]
    assert invoke("console.soundfont",file="Z-broken.sf2",route=tid,slot=first["id"])["isError"]
    assert set(path.parent.glob("plugins/*/state1/Bank.sf2"))==banks
    assert invoke("console.duplicate",tracks=[tid],playlist="copy",at="last",count=1)["isError"]
    assert invoke("console.pin_count",route=tid,slot=first["id"],count=2)["isError"]
    assert slot()["id"]==first["id"] and view()["revision"]==rev
    call("edit.redo")
    assert slot()["soundfont"]=="Other.sf2"
    call("edit.undo")
    assert slot()["id"]==first["id"]
    def reverb():
        return next(c for c in slot()["controls"] if c["index"]==5)["value"]
    assert reverb()==1
    call("console.value",route=tid,slot=first["id"],index=5,value=0.)
    assert reverb()==0
    call("edit.undo")
    assert reverb()==1
    call("edit.redo")
    assert reverb()==0
    assert invoke("console.remove",route=tid,slot=first["id"])["isError"]
    # Isolate the synth at Master. Other active sources would turn this
    # bit comparison into a test of the mixer's summing order.
    master=next(r["id"] for r in call("console.snapshot")["strips"] if r["master"])
    for r in call("console.snapshot")["strips"]:
        if r["id"] not in (master,tid) and not r["mute"]:
            call("console.mute",route=r["id"],enabled=True)
    for i,name in enumerate(("ToneLeft","ToneRight")):
        call("console.create",kind="bus",channels=1,count=1,name=name,master=True)
        dst=next(r["id"] for r in call("console.snapshot")["strips"] if r["name"]==name)
        call("console.pan",route=dst,value=float(i))
        call("console.patch",route=tid,out=i,target=dst,**{"in":0},enabled=True)
        call("console.patch",route=tid,out=i,target=master,**{"in":i},enabled=False)
    assert len(strip()["patch"])==2
    call("console.create_at",kind="midi",instrument="none",target="",at="last",master=False,channels=1,count=1,name="Rows")
    source=next(r["id"] for r in call("console.snapshot")["strips"] if r["name"]=="Rows")
    call("console.midi_patch",route=source,out=0,target=tid,**{"in":0},enabled=True)
    call("console.monitor",route=tid,choice=1,scope="single",routes=[])
    call("music.region",track=source,start=0,end=288000)
    cid=next(r["id"] for r in call("music.snapshot")["clips"] if r["track"]==source)
    expected=[]
    for ch in range(16):
        call("music.program",clip=cid,tick=240,channel=ch,bank_msb=0,bank_lsb=ch//2%2,program=ch%2)
        expected.append([480+ch*960,60,480,100,ch,64])
    expected.extend([16320,60,1440,28,ch,64] for ch in range(16))
    call("music.notes",clip=cid,mode="insert",before=[],after=expected)

    def spectrum(label,reverse=False):
        call("export.start",label=label,start=0,end=240000,format="wav",bits=32,normalize=False,peak=-1.,dither=False,routes=[tid])
        for _ in range(240):
            report=call("session.status")["export"]
            if report and report["state"]!="running":break
            time.sleep(.075)
        assert report["state"]=="finished",report
        output,=(path.parent/"export"/label).glob("*.wav")
        sf=c.CDLL("libsndfile.so.1")
        sf.sf_open.restype=c.c_void_p
        sf.sf_readf_float.restype=c.c_longlong
        meta=(c.c_int*8)()
        f=c.c_void_p(sf.sf_open(os.fsencode(output),0x10,c.byref(meta)))
        assert f and meta[2]==48000 and meta[3]==2,list(meta)
        try:
            buf=(c.c_float*480000)()
            assert sf.sf_readf_float(f,buf,c.c_longlong(240000))==240000
        finally:
            sf.sf_close(f)
        def tone(start,hz):
            signal=buf[2*start:2*(start+3200):2]
            w=math.tau*hz/48000.
            return math.hypot(*(sum(t(i*w)*x for i,x in enumerate(signal)) for t in (math.cos,math.sin)))/len(signal)
        pairs=[[tone(t*25//2+1400,hz) for hz in (300,900)] for t,*_ in expected[:16]]
        print("RESULT",label,"milli-amplitudes",[[round(v*1000,3) for v in pair] for pair in pairs],flush=True)
        for i,pair in enumerate(pairs):
            k=(i+i//2+reverse)%2
            assert pair[k]>max(.001,5*pair[1-k]),(i,pair)
        simultaneous=[tone(208000,hz) for hz in (300,900)]
        assert all(v>.005 for v in simultaneous),simultaneous
        assert max(map(abs,buf[-12000:]))<.00001
        print("PASS 16 simultaneous channels, both tones, silent release",simultaneous,flush=True)

    spectrum("banks")
    print("PASS 16 channels, independent programs in two banks",flush=True)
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
    out,=[p for p in sp.check_output(["jack_lsp"],text=True,timeout=5).splitlines() if p.endswith(":Rows/midi_out 1")]
    sp.run(["jack_connect",out,"Trio:monitor"],timeout=5,check=True)
    start=len(events())
    call("transport.seek",frame=0)
    call("transport.play",playing=True)
    wait_for(playing=True)
    duration=4.97
    time.sleep(duration)
    call("transport.play",playing=False)
    wait_for(playing=False)


    def notes(start):
        time.sleep(.25)
        return [r for r in events()[start:] if r[1]&240 in (128,144,192)
                or (r[1]&240==176 and r[2] in (0,32))]

    def verify(rows,_):
        wire=sorted([[t-rows[0][0],status,k,v] for t,status,k,v in rows])
        desired=[]
        for t,k,length,v,ch,release in expected:
            desired.extend([[t*25//2-3000,144+ch,k,v],[(t+length)*25//2-3000,128+ch,k,release]])
        for ch in range(16):
            desired.extend([[0,176+ch,0,0],[0,176+ch,32,ch//2%2],[0,192+ch,ch%2,0]])
        desired.sort()
        assert wire==desired,(len(wire),len(desired),[(a,b) for a,b in zip(wire,desired) if a!=b][:6])
        print("PASS JACK",len(wire),"control, program, attacks and releases at exact sample positions",flush=True)

    verify(notes(start),False)
    sp.run(["jack_disconnect",out,"Trio:monitor"],timeout=5,check=True)
    call("session.save")
    assert not any(f.is_symlink() for f in path.parent.rglob("*"))
    print("PASS Fluid bank, rejection, undo, redo, switch back and save",flush=True)
    click(width-17,14)
    assert app.wait(timeout=20)==0

    (folder/"Lab.sf2").rename(Path("removed.sf2"))
    Path("fluid.lua").write_text("""
        for _,r in ipairs(daw.console.snapshot({}).strips) do
            for _,p in ipairs(r.slots) do
                if p.uri=="urn:ardour:a-fluidsynth" then
                    assert(p.soundfont=="Lab.sf2")
                    daw.console.soundfont({route=r.id,slot=p.id,file="Other.sf2"})
                    daw.edit.undo({})
                    return 16
                end
            end
        end
        error("Fluid not restored")
    """)
    script=sp.Popen(launch[:3]+[str(path.absolute()),"--live","--lua","/test/fluid.lua"],stdout=sp.PIPE,text=True)
    children.append(script)
    assert select.select([script.stdout],[],[],20)[0]
    assert float(script.stdout.readline())==16
    time.sleep(.4)
    click(width-17,14)
    assert script.wait(timeout=20)==0
    if Path("/gtk").is_dir():
        from runpy import run_path
        run_path("/midi_ensemble.py")["gtk_replay"](path,children,key,control,click,shot,
            events,notes,verify,track="Rows",duration=duration)
    assert client.communicate("q",timeout=8) and client.returncode==0
    print("PASS portable state, GPUI reload and Lua rollback",flush=True)

    copy=Path("lost/Studio")
    shutil.copytree(path.parent,copy)
    (copy/"plugins"/first["id"]/"state1/Bank.sf2").rename("hidden.sf2")
    before=set(Path("exports").glob("dawlab-*/Studio/Studio.ardour"))
    repair=reopen(copy/path.name)
    path,=set(Path("exports").glob("dawlab-*/Studio/Studio.ardour"))-before
    prev=slot()
    assert prev["soundfont_missing"] and prev["soundfont"]=="Lab.sf2"
    assert invoke("session.save")["isError"]
    assert invoke("export.start",label="lost",start=0,end=240000,format="wav",bits=32,
                  normalize=False,peak=-1.,dither=False,routes=[tid])["isError"]
    call("console.soundfont",route=tid,slot=prev["id"],file="Other.sf2")
    fresh=slot()
    assert not fresh["soundfont_missing"] and fresh["soundfont"]=="Other.sf2"
    call("edit.undo")
    assert slot()["id"]==prev["id"] and slot()["soundfont_missing"]
    call("edit.redo")
    assert slot()["id"]==fresh["id"] and not slot()["soundfont_missing"]
    call("console.parameter",route=tid,slot=fresh["id"],index=5,value=0.)
    assert reverb()==0
    call("session.save")
    spectrum("replaced",True)
    click(width-17,14)
    assert repair.wait(timeout=20)==0
    print("PASS missing SoundFont reported, write blocked and replacement reversible",flush=True)
