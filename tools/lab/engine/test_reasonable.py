# SPDX-License-Identifier: GPL-3.0-or-later
"""INST-02 and MIDI-05. Test the shipped synthesizer without external media."""
import ctypes as c
import json
import math
import os
from pathlib import Path
import select
import shutil
import subprocess as sp
import sys
import tempfile
import time


def exercise(call,invoke,key,control,view,wait_view,wait_for,children,click,width,app,launch,references,shot):
    assert Path.cwd()==Path("/test") and not Path("/dev/snd").exists()
    path,=Path("exports").glob("dawlab-*/Touch/Touch.ardour")
    original=call("music.snapshot")
    assert not original["clips"] and not any(r["midi_track"] for r in original["console"])
    call("console.create_at",kind="midi",instrument="reasonable",target="",at="last",master=True,channels=1,count=1,name="Tone")
    tone=next(r for r in call("console.snapshot")["strips"] if r["name"]=="Tone")
    tid=tone["id"]
    synth,=[f for f in tone["slots"] if f["kind"]=="instrument"]
    print("RESULT Tone",synth["uri"],tone["midi_outputs"],tone["outputs"],flush=True)
    assert synth["uri"]=="https://community.ardour.org/node/7596" and tone["outputs"]==2
    call("music.region",track=tid,start=0,end=192000)
    call("session.set_end",frame=192000)
    def clip():
        return next(r for r in call("music.snapshot")["clips"] if r["track"]==tid)
    cid=clip()["id"]
    expected=[[480,60,480,32,1,39],[4320,60,480,96,1,37]]
    expected.extend([8160,pitch,480,82,1,55] for pitch in (60,64,67))
    call("music.notes",clip=cid,mode="insert",before=[],after=expected)

    def pedal(tick,value):
        call("music.cc",clip=cid,channel=1,tick=tick,controller=64,value=value)

    def pcm(label):
        call("export.start",label=label,start=0,end=192000,format="wav",bits=32,normalize=False,peak=-1.,dither=False,routes=[])
        for _ in range(240):
            job=call("session.status")["export"]
            if job and job["state"]!="running":break
            time.sleep(.075)
        assert job["state"]=="finished",job
        output,=(path.parent/"export"/label).glob("*.wav")
        sf=c.CDLL("libsndfile.so.1")
        sf.sf_open.restype=c.c_void_p
        sf.sf_readf_float.restype=c.c_longlong
        meta=(c.c_int*8)()
        f=c.c_void_p(sf.sf_open(os.fsencode(output),0x10,c.byref(meta)))
        assert f and meta[2]==48000 and meta[3]==2,list(meta)
        try:
            buf=(c.c_float*384000)()
            assert sf.sf_readf_float(f,buf,c.c_longlong(192000))==192000
        finally:
            sf.sf_close(f)
        return buf

    pedal(10560,0)
    dry=pcm("Dry")
    pedal(7920,127)
    sustained=pcm("Down")
    assert clip()["cc"]==[[7920,64,127,1],[10560,64,0,1]]
    call("edit.undo")
    assert clip()["cc"]==[[10560,64,0,1]]
    assert bytes(dry)==bytes(pcm("Undo"))
    call("edit.redo")
    assert bytes(sustained)==bytes(pcm("Redo"))
    def rms(data,start):
        return math.sqrt(sum(x*x for x in data[start*2:start*2+8000:2])/4000)
    for buf in (dry,sustained):
        print("RESULT rms",[round(rms(buf,t),8) for t in (0,7200,55200,103400,119000,144000)],flush=True)
    assert rms(dry,0)<1e-8 and rms(dry,7200)>.0001
    assert rms(dry,55200)>2.7*rms(dry,7200)
    assert rms(sustained,103400)>.001 and rms(sustained,119000)>.0001
    assert rms(dry,119000)<1e-7 and max(map(abs,sustained[288000:]))<1e-7
    print("PASS velocity 32 and 96, three simultaneous attacks, pedal tail, release, PCM Undo/Redo",flush=True)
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
    out,=[p for p in sp.check_output(["jack_lsp"],text=True,timeout=5).splitlines() if p.endswith(":Tone/midi_out 1")]
    sp.run(["jack_connect",out,"Trio:monitor"],timeout=5,check=True)
    start=len(events())
    call("transport.seek",frame=0)
    call("transport.play",playing=True)
    wait_for(playing=True)
    duration=3.25
    time.sleep(duration)
    call("transport.play",playing=False)
    wait_for(playing=False)


    def notes(start):
        time.sleep(.2)
        return [r for r in events()[start:] if r[1]&240 in (128,144) or r[1]==177 and r[2]==64]

    def verify(rows,_):
        wire=sorted([[t-rows[0][0],status,k,v] for t,status,k,v in rows])
        desired=[[(t-480)*25//2,177,64,v] for t,v in ((7920,127),(10560,0))]
        for t,k,length,v,ch,release in expected:
            desired.extend([[(t-480)*25//2,144+ch,k,v],[(t+length-480)*25//2,128+ch,k,release]])
        desired.sort()
        performance=[r for r in wire if r[0]<138000]
        assert performance==desired,(wire,desired)
        # The transport separately resolves sustain on every output at
        # stop, after the end of the phrase. These are not clip events.
        resets=wire[len(performance):]
        assert all(r[1:]==[177,64,0] for r in resets),resets
        print("PASS JACK",len(performance),"note edges and two discrete pedal events, stop resets",resets,flush=True)

    verify(notes(start),False)
    sp.run(["jack_disconnect",out,"Trio:monitor"],timeout=5,check=True)
    call("session.save")
    click(width-17,14)
    assert app.wait(timeout=20)==0
    if Path("/gtk").is_dir():
        from runpy import run_path
        run_path("/midi_ensemble.py")["gtk_replay"](path,children,key,control,click,shot,
            events,notes,verify,track="Tone",duration=duration)
    assert client.communicate("q",timeout=8) and client.returncode==0


def compare(exports,host):
    sys.path.insert(0,str(Path(__file__).resolve().parents[1]))
    from test_pcm import payload, run, STUDIO_BIN
    saved,=exports.glob("dawlab-*/Touch/Touch.ardour")
    render=Path(__file__).resolve().parents[1]/"music/render.py"
    live,=(saved.parent/"export/Redo").glob("*.wav")
    with tempfile.TemporaryDirectory() as work:
        tmp=Path(work)
        master=tmp/"master.wav"
        sp.run([sys.executable,"-B",render,host,STUDIO_BIN.parent,saved,master],check=True,timeout=90)
        stock=tmp/"stock.wav"
        copy=shutil.copytree(saved.parent,tmp/"Touch")
        run(tmp/"profile","/usr/bin/ardour9-export","-s","48000","-b","float","-o",stock,copy,"Touch",
            lv2="/usr/lib/ardour9/LV2")
        data=payload(master,"float",192000)
        assert data==payload(live,"float",192000)
        assert data==payload(stock,"float",192000)
        print("PASS 192000 stereo frames identical in the live job, reopened copy and stock Ardour",flush=True)
