# SPDX-License-Identifier: GPL-3.0-or-later
"""PIN-02/04/05. Use --music --pin-channels to trace every replica by its input impulse."""
import ctypes as c
import os
from pathlib import Path
import time


def exercise(call,invoke,click,app,width,key):
    assert Path.cwd()==Path("/test") and not Path("/dev/snd").exists()

    def strip(name):
        return next(r for r in call("console.snapshot")["strips"] if r["name"]==name)

    buses={16:"Octet",8:"Wide",2:"Pair",1:"Mono"}
    ids={16:strip("Octet")["id"]}
    for n,name in list(buses.items())[1:]:
        call("console.create",kind="bus",channels=n,count=1,name=name,master=False)
        ids[n]=strip(name)["id"]
        call("console.patch_bank",route=ids[16],target=ids[n],out=0,count=n,mode="add",
             type="audio",old_target="",old_in=0,**{"in":0})
        if n==1:
            call("console.pan",route=ids[1],value=0.)
    assert all(not strip(name)["patch"] for name in ("Wide","Pair","Mono"))

    sf=c.CDLL("libsndfile.so.1")
    sf.sf_open.restype=c.c_void_p
    sf.sf_readf_float.restype=c.c_longlong
    frames=60000

    def read(label,n):
        path,=Path("exports").glob(f"dawlab-*/Music/export/{label}/*-{buses[n]}.wav")
        meta=(c.c_int*8)()
        f=c.c_void_p(sf.sf_open(os.fsencode(path),0x10,c.byref(meta)))
        assert f and meta[2]==48000 and meta[3]==max(2,n),list(meta)
        try:
            buf=(c.c_float*(frames*meta[3]))()
            assert sf.sf_readf_float(f,buf,c.c_longlong(frames))==frames
        finally:
            sf.sf_close(f)
        signals=[[] for _ in range(meta[3])]
        for i,v in enumerate(buf):
            if abs(v)>1.e-7:
                signals[i%meta[3]].append((i//meta[3],v))
        if n==1:assert not signals[1],signals
        return signals[:n]

    def render(label,sizes):
        call("export.start",label=label,start=0,end=frames,format="wav",bits=32,normalize=False,
             peak=-1.,dither=False,routes=[ids[n] for n in sizes])
        for _ in range(300):
            job=call("session.status")["export"]
            if job and job["state"]!="running":break
            time.sleep(.075)
        assert job["state"]=="finished" and len(job["files"])==len(sizes),job
        return {n:read(label,n) for n in sizes}

    def compare(observed,original,gain):
        assert len(observed)==len(original)==1,(observed,original)
        t,v=observed[0]
        at,source=original[0]
        assert at==t and abs(source*gain-v)<1.e-6,(observed,original,gain)

    assert not strip("Wide")["pan_bypass"]
    mixed=render("Surround",[8])[8]
    assert any(len(x)>1 for x in mixed),mixed
    assert invoke("console.pan_bypass",route=ids[1],enabled=True)["isError"]
    call("console.pan_bypass",route=ids[8],enabled=True)
    assert strip("Wide")["pan_bypass"]
    call("edit.undo")
    assert not strip("Wide")["pan_bypass"]
    call("edit.redo")
    assert strip("Wide")["pan_bypass"]
    print("PASS spatial mix and explicit multichannel pan bypass with undo/redo",flush=True)
    dry=render("Dry",buses)
    for i,channel in enumerate(dry[16]):
        at=(i//2+1)*6000+(11+i//2 if i%2 else 0)
        assert len(channel)==1 and channel[0][0]==at and channel[0][1]*(-1 if i%2 else 1)>0,(i,channel)
    print("PASS 16 independently timed signed impulses",flush=True)
    fx={}
    def effect(n):
        return next(s for s in strip(buses[n])["slots"] if s["uri"]=="urn:ardour:a-comp")

    for n in buses:
        call("console.insert",route=ids[n],uri="urn:ardour:a-comp",post=False)
        slot=effect(n)
        assert slot["inputs"]==slot["outputs"]==slot["instances"]==n,(n,slot["pins"])
        assert slot["pins"]["outgoing"]==[[i] for i in range(n)]
        assert [row[0] for row in slot["pins"]["incoming"]]==list(range(n))
        fx[n]=dict(route=ids[n],slot=slot["id"])
        for index,value in [(3,1.),(5,6.)]:
            call("console.value",**fx[n],index=index,value=value)
    amplified=render("Gain",buses)
    gain=10**(6/20)
    for n in buses:
        for i in range(n):
            compare(dry[n][i],dry[16][i],1.)
            compare(amplified[n][i],dry[n][i],gain if n==16 else gain*gain)
    print("PASS 1/2/8/16 independent ACE copies at matching widths, gain, timing and polarity",flush=True)

    call("console.remove",**fx[16])
    call("console.pin_count",**fx[8],count=2)
    spec=dict(**fx[8],type="audio",instances=2,incoming=[7,-1,7,-1],
              outgoing=[0,1],thru=[-1,-1,2,3,4,5,6,-1])
    call("console.pin_map",**spec)
    wired=effect(8)["pins"]
    assert wired["incoming"]==[[7,None],[7,None]] and wired["outgoing"]==[[0],[1]],wired
    assert invoke("console.pin_map",**dict(spec,outgoing=[1,1]))["isError"]
    assert effect(8)["pins"]==wired
    call("edit.undo")
    call("edit.redo")
    assert effect(8)["pins"]==wired
    fanout=render("Fanout",[8])[8]
    for i in range(2):compare(fanout[i],dry[8][7],gain)
    for i in range(2,7):compare(fanout[i],dry[8][i],1.)
    assert fanout[7]==[],fanout
    print("PASS 8 to 2 copies, one input feeds two replicas, five thru, disconnected output silent",flush=True)
    call("workspace.show",page="mixer")
    time.sleep(.65)
    click(455,961,3)
    time.sleep(.45)
    import subprocess as sp
    sp.run(["magick","import","-window","root","/test/direct.png"],check=True)
    assert strip("Octet")["pan_bypass"]
    click(669,507)
    time.sleep(.5)
    assert not strip("Octet")["pan_bypass"]
    key("Escape")
    call("edit.undo")
    assert strip("Octet")["pan_bypass"]
    print("PASS GPUI direct switch on 16 instrument outputs, undo restored default",flush=True)
    click(width-17,14)
    assert app.wait(timeout=20)==0
