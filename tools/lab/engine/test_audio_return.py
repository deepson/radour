# SPDX-License-Identifier: GPL-3.0-or-later
"""IO-02, IO-10. Run via --workspace --audio-return with a private PipeWire server."""
import ctypes as c
import json
import os
from pathlib import Path
import subprocess as sp
import time


def exercise(call,key,wait_for,wait_view,children,references):
    assert Path.cwd()==Path("/test") and not Path("/dev/snd").exists()

    def start():
        process=sp.Popen(["/stereofx"],stdin=sp.PIPE,stdout=sp.PIPE,text=True)
        children.append(process)
        assert process.stdout.readline().strip()=="ready"
        return process

    def track(name):
        return next(r for r in call("console.snapshot")["strips"] if r["name"]==name)

    def toggle(target,channel,enable,check=False):
        dry=target=="Ника"
        name=f"{target}  ·  {channel+1}"
        external="StereoFX:"+("dry" if dry else ("left","right")[channel])
        params=dict(enabled=True,sources="tracks" if dry else "apps",
                    targets="apps" if dry else ("tracks" if target=="Print" else "buses"),row=0,column=0)
        data=call("workspace.connections",**params)["connections"]
        params["row"]=data["sources_list"].index(name if dry else external)
        params["column"]=data["targets_list"].index(external if dry else name)
        selected=call("workspace.connections",**params)["connections"]
        assert selected["connected"]!=enable,selected
        if check:assert selected["remembered"],selected
        key("Return")
        wait_view(lambda v:v["connections"] and v["connections"]["connected"]==enable)

    def patch(check=False):
        key("a",alt=True,shift=True)
        key("F5")
        time.sleep(.45)
        toggle("Ника",0,True,check)
        for target in ("Return","Print"):
            for channel in (0,1):
                toggle(target,channel,True,check)
        key("Escape")

    def regions():
        return {r["id"] for r in call("session.regions")["value"]}

    probe=start()
    voice=track("Ника")
    for out,target,inp in voice["patch"]:
        call("console.patch",route=voice["id"],out=out,target=target,enabled=False,**{"in":inp})
    for name in ("Return","Print"):
        call("console.create",kind="bus" if name=="Return" else "track",channels=2,count=1,name=name,master=name=="Return")
    patch()
    assert not track("Ника")["patch"] and not track("Print")["patch"]
    assert len(track("Return")["patch"])==2
    # The next application source must never inherit a departed port's
    # keyboard action. Keep the matrix open across both hotplug events.
    params=dict(enabled=True,sources="apps",targets="tracks",row=0,column=0)
    grid=call("workspace.connections",**params)["connections"]
    params.update(row=grid["sources_list"].index("StereoFX:right"),
                  column=grid["targets_list"].index("Print  ·  2"))
    assert call("workspace.connections",**params)["connections"]["connected"]
    probe.communicate("q",timeout=4)
    key("F5")
    state=wait_view(lambda v:v["connections"].get("selection_lost",False))
    rev=state["revision"]
    assert state["connections"]["connected"] is None
    key("Return")
    key("space")
    time.sleep(.4)
    assert call("workspace.status")["revision"]==rev
    assert not call("session.status")["playing"]
    # Re-select a surviving port and verify its name after the original
    # client comes back earlier in the list.
    choices=state["connections"]["sources_list"]
    assert choices and not any(p.startswith("StereoFX:") for p in choices)
    params["row"]=len(choices)-1
    selected=call("workspace.connections",**params)["connections"]
    assert not selected["connected"]
    probe=start()
    key("F5")
    updated=wait_view(lambda v:"StereoFX:right" in v["connections"]["sources_list"])["connections"]
    assert updated["sources_list"][updated["row"]]==choices[-1] and not updated["connected"],updated
    key("Escape")
    print("PASS vanished source blocks Enter and Space, surviving selection follows its port across F5",flush=True)
    patch(True)
    print("PASS external application stopped and returned, manual reassignment, no direct dry or record path to master",flush=True)
    before=regions()
    tid=track("Print")["id"]
    call("workspace.record_target",route=tid)
    call("transport.seek",frame=112000)
    time.sleep(.4)
    key("space",shift=True)
    wait_for(recording=True,playing=True)
    wait_view(lambda v:v["capture_wave"]["end"]>56000)
    saved,=set(Path("exports").glob("dawlab-*/Studio/Studio.ardour"))-references
    paths=json.loads((saved.parent/".dawlab-recording.json").read_text())["paths"]
    key("space")
    wait_for(recording=False,playing=False)
    new,=regions()-before
    take=call("clip.snapshot",region=new)
    assert take["track"]==tid and take["start"]==112000 and take["length"]>=48000
    sf=c.CDLL("libsndfile.so.1")
    sf.sf_open.restype=c.c_void_p
    sf.sf_readf_float.restype=c.c_longlong
    def read(path):
        meta=(c.c_int*8)()
        f=c.c_void_p(sf.sf_open(os.fsencode(saved.parent/path),0x10,c.byref(meta)))
        assert f and meta[2]==48000 and meta[3]==1
        try:
            buf=(c.c_float*48000)()
            assert sf.sf_readf_float(f,buf,c.c_longlong(48000))==48000
            return buf
        finally:
            sf.sf_close(f)
    left,right=map(read,paths)
    error=max(abs(l+2*r) for l,r in zip(left,right,strict=True))
    print("RESULT StereoFX",max(map(abs,left)),max(map(abs,right)),error,flush=True)
    assert max(map(abs,left))>.001 and error<2e-6
    call("edit.undo")
    assert regions()==before
    call("edit.redo")
    assert regions()==before|{new}
    call("session.save")
    probe.communicate("q",timeout=4)
    print("PASS processed return on separate stereo bus, two recorded sources, exact polarity and channel alignment, Undo/Redo",flush=True)
