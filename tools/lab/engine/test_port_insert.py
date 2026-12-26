# SPDX-License-Identifier: GPL-3.0-or-later
"""IO-06. Use --workspace --port-insert inside test_live_ui's private JACK graph."""
from pathlib import Path
import ctypes as c
import json
import os
import subprocess as sp
import time
import xml.etree.ElementTree as ET


def exercise(call,invoke,key,click,wait_for,wait_view,page,shot,voice,reopen,children):
    assert Path.cwd()==Path("/test") and not Path("/dev/snd").exists()
    probe=sp.Popen(["/loopback"],stdin=sp.PIPE,stdout=sp.PIPE,text=True)
    children.append(probe)
    ready,period=probe.stdout.readline().strip().split()
    assert ready=="ready"
    key("F4")
    page("mixer")
    key("a",alt=True,shift=True)
    key("F5")
    time.sleep(.45)
    grid=call("workspace.connections",enabled=True,sources="tracks",targets="apps",row=0,column=0)["connections"]
    assert grid["targets_list"][:1]==["RoundTrip:receive"],grid
    key("Escape")
    time.sleep(.4)

    rid=voice()["id"]
    def slot():
        pi,=[s for s in voice()["slots"] if s["kind"]=="port"]
        assert "RoundTrip" not in str(pi)
        return pi

    def data():
        return slot()["port_insert"]

    call("console.port_insert",route=rid,post=False)
    arg=dict(route=rid,slot=slot()["id"])
    print("SLOTS",[(s["name"],s["inputs"],s["outputs"]) for s in voice()["slots"]],data(),flush=True)
    assert not slot()["enabled"] and data()==dict(measured=0,width=1,returns=0,sends=0)
    call("edit.undo")
    assert not any(s["kind"]=="port" for s in voice()["slots"])
    call("edit.redo")
    assert slot()["id"]==arg["slot"]
    print("PASS native PortInsert bypass at creation and undo/redo without JACK connections",flush=True)
    shot("loop-ready")
    def select(row,name):
        click(340,437,3)
        time.sleep(.25)
        shot("loop-"+name)
        click(480,498+25*row)
        time.sleep(.55)

    select(3,"send")
    assert data()["sends"]==1 and data()["returns"]==0,data()
    assert invoke("edit.undo")["isError"] and data()["sends"]==1
    select(0,"no-return")
    assert not slot()["enabled"]
    select(11,"return")
    assert data()["returns"]==1,data()
    select(1,"measure")
    measured=data()["measured"]
    print("LOOP delay",measured,"quantum",period,"measured by",slot()["latency"],flush=True)
    # Ardour AudioPort runs a resampler on each external endpoint, even
    # at unity speed. The private stock profile has quality 17 (16 samples).
    assert measured==317+int(period)+2*16 and slot()["latency"] in (0,measured)
    probe.stdin.write("m")
    probe.stdin.flush()
    select(1,"silent")
    time.sleep(1.7)
    assert data()["measured"]==measured
    probe.stdin.write("u")
    probe.stdin.flush()
    select(0,"enable")
    assert slot()["enabled"] and slot()["latency"]==measured,slot()
    assert invoke("console.port_remove",**arg)["isError"]
    assert invoke("console.insert",route=rid,uri="urn:ardour:a-reverb",post=False)["isError"]
    assert data()==dict(measured=measured,width=1,returns=1,sends=1)
    print("PASS MTDM loop, prior calibration retained on silence, removal blocked while active",flush=True)
    # Retain two real plugins around the insert, with unity bypass for a
    # sample-accurate test pulse. Split the real external return to
    # Print L and record an independent copy of the input on Print R.
    for p in voice()["slots"]:
        if p["kind"]=="fx" and p["enabled"]:
            call("console.enable",route=rid,slot=p["id"],enabled=False)
    fx=[s["id"] for s in voice()["slots"] if s["kind"]=="fx"]
    call("console.place",**arg,target=fx[-1])
    order=[s["id"] for s in voice()["slots"]]
    i=order.index(arg["slot"])
    assert order[i-1]==fx[-2] and order[i+1]==fx[-1]
    assert data()["measured"]==measured and slot()["enabled"]
    assert invoke("export.start",label="loop",start=0,end=384000,format="wav",bits=32,
                  normalize=False,peak=-1.,dither=False,routes=[rid])["isError"]
    call("console.create",kind="track",channels=2,count=1,name="Print",master=False)
    tid=next(r["id"] for r in call("console.snapshot")["strips"] if r["name"]=="Print")
    call("console.pan",route=rid,value=0.)
    call("console.gain",route=rid,value=1.)
    key("a",alt=True,shift=True)
    for port,target in [("tick","Ника  ·  1"),("back","Print  ·  1"),("tick","Print  ·  2")]:
        opt=dict(enabled=True,sources="apps",targets="tracks",row=0,column=0)
        grid=call("workspace.connections",**opt)["connections"]
        opt.update(row=grid["sources_list"].index("RoundTrip:"+port),column=grid["targets_list"].index(target))
        call("workspace.connections",**opt)
        key("Return")
        wait_view(lambda v:v["connections"] and v["connections"]["connected"])
    key("Escape")
    call("console.monitor",route=rid,scope="single",routes=[],choice=1)
    call("workspace.record_target",route=tid)
    call("transport.seek",frame=112000)
    time.sleep(.45)
    key("space",shift=True)
    wait_for(recording=True,playing=True)
    wait_view(lambda v:v["capture_wave"]["end"]>56000)
    journal,=Path("exports").glob("dawlab-*/Studio/.dawlab-recording.json")
    paths=json.loads(journal.read_text())["paths"]
    key("space")
    wait_for(recording=False,playing=False)
    call("workspace.record_target",route="")
    sf=c.CDLL("libsndfile.so.1")
    sf.sf_open.restype=c.c_void_p
    sf.sf_readf_float.restype=c.c_longlong
    def read(path):
        meta=(c.c_int*8)()
        f=c.c_void_p(sf.sf_open(os.fsencode(journal.parent/path),0x10,c.byref(meta)))
        assert f and meta[2]==48000 and meta[3]==1
        try:
            buf=(c.c_float*48000)()
            assert sf.sf_readf_float(f,buf,c.c_longlong(48000))==48000
            return [(i,sample) for i,sample in enumerate(buf) if abs(sample)>.001]
        finally:
            sf.sf_close(f)
    left,right=map(read,paths)
    print("IMPULSES",len(left),len(right),left[:7],right[:7],flush=True)
    assert 4<=len(left)<=6 and 4<=len(right)<=6
    assert all(abs(v-.125)<1.e-5 for _,v in left) and all(abs(v-.25)<1.e-5 for _,v in right)
    # Match each impulse against its own reference. The virtual backend
    # may shift the phase of both channels by a quantum under load.
    expected=[r+measured for r,_ in right if r+measured<48000]
    assert len(expected)>=4 and [l for l,_ in left if l>=measured]==expected,(left,right,measured)
    print("PASS recorded impulse delay, half amplitude and live insert between processors",flush=True)
    amp=next(s["id"] for s in voice()["slots"] if s["kind"]=="fader")
    call("console.place",**arg,target=amp)
    for sid in fx:
        call("console.enable",route=rid,slot=sid,enabled=True)
    call("session.save")
    probe.communicate("q",timeout=4)
    time.sleep(.5)
    saved=reopen()
    node=ET.parse(saved).find(".//Processor[@type='port']")
    assert node is not None and int(node.get("latency"))==measured
    assert {h.get("name") for h in node.findall("Extra/RadourPortHints/Hint")}=={"RoundTrip:receive","RoundTrip:back"}
    assert data()==dict(measured=measured,width=1,returns=0,sends=0)
    assert slot()["enabled"]
    key("F4")
    page("mixer")
    shot("loop-missing")
    select(0,"disable")
    assert not slot()["enabled"]
    for _ in range(12):
        call("console.port_remove",**arg)
        call("edit.undo")
        assert not slot()["enabled"]
        assert data()==dict(measured=measured,width=1,returns=0,sends=0)
    print("PASS 12 immediate PortInsert removals and undo without reconnecting JACK",flush=True)
    print("PASS missing return after restart, native latency and labels, offline removal and undo",flush=True)
