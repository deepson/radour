# SPDX-License-Identifier: GPL-3.0-or-later
"""IO-08. Check the recording boundary with three independent native ACE EQs."""
from pathlib import Path
import ctypes as c
import json
import math
import os
import shutil
import subprocess as sp
import time
import xml.etree.ElementTree as ET


def exercise(call,invoke,key,click,wait_view,wait_for,page,view,shot,voice,reopen,children):
    assert Path.cwd()==Path("/test") and not Path("/dev/snd").exists()
    def start_probe():
        probe=sp.Popen(["/keyprobe"],stdin=sp.PIPE,stdout=sp.PIPE,text=True)
        children.append(probe)
        assert probe.stdout.readline().strip()=="ready"
        return probe
    probe=start_probe()
    key("F4")
    page("mixer")
    key("a",alt=True,shift=True)
    key("F5")
    time.sleep(.5)
    key("Escape")
    time.sleep(.3)
    rid=voice()["id"]
    def point(input):
        p,=[p for p in voice()["io_processors"] if p["input"]==input]
        assert "KeyProbe" not in str(p) and p["channel"]==0 and p["uri"]=="urn:ardour:a-eq"
        return p

    def peak():
        probe.stdin.write("p")
        probe.stdin.flush()
        return float(probe.stdout.readline())

    eq=None
    for s in voice()["slots"]:
        if s["uri"]=="urn:ardour:a-eq":eq=dict(route=rid,slot=s["id"],index=16)
        elif s["kind"]=="fx":call("console.enable",route=rid,slot=s["id"],enabled=False)
    assert eq
    call("console.gain",route=rid,value=1.)
    call("console.pan",route=rid,value=0.)
    call("console.value",**eq,value=-6.)
    args={}
    for input in (True,False):
        spec=dict(route=rid,input=input,channel=0)
        if input:
            click(342,183)
            shot("quick-add")
            click(486,223)
            time.sleep(.45)
        else:
            call("console.io_add",**spec)
        p=point(input)
        args[input]=dict(**spec,slot=p["slot"])
        assert not p["connected"] and p["value"]==0
        assert invoke("console.io_add",**spec)["isError"]
        assert invoke("console.io_level",**args[input],value=24.)["isError"]
        call("console.io_level",**args[input],value=-6.)
        call("console.io_remove",**args[input])
        for _ in range(6):
            call("edit.undo")
            assert point(input)==dict(p,value=-6.)
            call("edit.redo")
        call("edit.undo")
        assert point(input)==dict(p,value=-6.)
        call("edit.undo")
        assert point(input)==p
        call("edit.redo")
        assert point(input)==dict(p,value=-6.)
    print("PASS independent input and output IOPlug, range and occupied channel guards, stable IDs on undo",flush=True)
    assert invoke("workspace.record_target",route=rid)["isError"]
    def patch(input,remembered=False):
        banks=dict(enabled=True,sources="apps" if input else "tracks",targets="tracks" if input else "apps",row=0,column=0)
        data=call("workspace.connections",**banks)["connections"]
        name=voice()["name"]+"  ·  1"
        banks["row"]=data["sources_list"].index("KeyProbe:envelope" if input else name)
        banks["column"]=data["targets_list"].index(name if input else "KeyProbe:measure")
        selected=call("workspace.connections",**banks)["connections"]
        assert not selected["connected"] and selected["remembered"]==remembered,selected
        assert selected["via"]==dict(slot=args[input]["slot"],uri="urn:ardour:a-eq",value=-6.),selected
        key("Return")
        wait_view(lambda v:v["connections"] and v["connections"]["connected"])
        assert point(input)["connected"],point(input)
        shot(("io-in" if input else "io-out")+("-return" if remembered else ""))
        assert invoke("console.io_remove",**args[input])["isError"]
        key("Escape")
    for input in (True,False):patch(input)
    for input in (True,False):
        click(342,183 if input else 977)
        shot("quick-in" if input else "quick-out")
        click(475,248 if input else 661)
        time.sleep(.45)
        assert point(input)["value"]==-12. and point(not input)["value"]==-6.,point(input)
        call("edit.undo")
        assert point(input)["value"]==-6. and point(input)["connected"]
        key("Escape")
    print("PASS quick picker edits only its own JACK stage, undo preserves both external taps",flush=True)
    call("console.monitor",route=rid,choice=1,scope="single",routes=[])
    call("workspace.record_target",route=rid)
    call("transport.seek",frame=112000)
    time.sleep(.4)
    key("space",shift=True)
    wait_for(recording=True,playing=True)
    peak()
    wait_view(lambda v:v["capture_wave"]["end"]>58000)
    high=peak()
    journal,=Path("exports").glob("dawlab-*/Studio/.dawlab-recording.json")
    path,=json.loads(journal.read_text())["paths"]
    key("space")
    wait_for(recording=False,playing=False)
    call("workspace.record_target",route="")
    sf=c.CDLL("libsndfile.so.1")
    sf.sf_open.restype=c.c_void_p
    sf.sf_readf_float.restype=c.c_longlong
    meta=(c.c_int*8)()
    f=c.c_void_p(sf.sf_open(os.fsencode(journal.parent/path),0x10,c.byref(meta)))
    assert f and meta[2]==48000 and meta[3]==1
    try:
        buf=(c.c_float*48000)()
        assert sf.sf_readf_float(f,buf,c.c_longlong(48000))==48000
    finally:
        sf.sf_close(f)
    printed=max(map(abs,buf[24000:]))
    print("RESULT dB recorded, output",20*math.log10(printed/.5),20*math.log10(high/.5),flush=True)
    assert abs(20*math.log10(printed/.5)+6)<.05
    assert abs(20*math.log10(high/.5)+18)<.05
    call("session.save")
    probe.communicate("q",timeout=4)
    saved=reopen()
    assert len(ET.parse(saved).findall("./IOPlugins/IOPlug"))==2
    for input,spec in args.items():
        p=point(input)
        assert p["slot"]==spec["slot"] and not p["connected"] and p["value"]==-6.,p
    print("PASS pre effect printed once, strip and output processing only on monitoring path, native reopen",flush=True)
    probe=start_probe()
    call("workspace.connections",enabled=True,sources="apps",targets="tracks",row=0,column=0)
    key("F5")
    time.sleep(.5)
    assert peak()==0.
    for input in (True,False):patch(input,True)
    assert all(point(input)["connected"] for input in (True,False))
    print("PASS IOPlug external names remembered, no implicit reconnection, both directions restored explicitly",flush=True)
    probe.communicate("q",timeout=4)
    # The GUI offers exactly one point on a channel. Do not lose an
    # unsupported native graph on a round trip through the host.
    original=saved.read_bytes()
    for trial in ("orphan","other"):
        root=Path(trial)/"Studio"
        shutil.copytree(saved.parent,root)
        (root/".dawlab-copy-v1").write_text(saved.name)
        file=(root/saved.name).absolute()
        state=ET.parse(file)
        if trial=="orphan":
            for port in state.findall(".//IO/Port"):
                for edge in port.findall("Connection"):port.remove(edge)
        else:
            state.find("./IOPlugins/IOPlug").set("unique-id","urn:ardour:a-comp")
        state.write(file,encoding="utf-8",xml_declaration=True)
        with sp.Popen(["/app/host/dawlab-engine",file,"--verify"],env={"XDG_RUNTIME_DIR":"/test/runtime"},
                      stdin=sp.PIPE,stdout=sp.PIPE,text=True) as peer:
            peer.stdin.write(json.dumps([1,0,"",0,"hello"])+"\n")
            peer.stdin.flush()
            version=json.loads(peer.stdout.readline())["version"]
            request=[1,1,version["instance"],version["revision"],"session.open_render_copy"]
            result,_=peer.communicate(json.dumps(request)+"\n",timeout=10)
            assert peer.returncode==1 and json.loads(result)["error"]=="unsupported_plugin",(trial,result)
        assert saved.read_bytes()==original
    print("PASS isolated render copy rejects orphan or unsupported IOPlug without touching saved session",flush=True)
