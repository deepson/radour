# SPDX-License-Identifier: GPL-3.0-or-later
"""IO-01/09. Matrix fan-out and a virtual stereo device with two simultaneous taps."""
from pathlib import Path
import subprocess as sp
import time


def exercise(call,invoke,key,wait_view,wait_for,shot,reopen,children):
    assert Path.cwd()==Path("/test") and not Path("/dev/snd").exists()
    probe=sp.Popen(["/keyprobe","--sum"],stdin=sp.PIPE,stdout=sp.PIPE,text=True)
    children.append(probe)
    assert probe.stdout.readline().strip()=="ready"

    def strip(name):
        return next(r for r in call("console.snapshot")["strips"] if r["name"]==name)

    def peak():
        probe.stdin.write("p")
        probe.stdin.flush()
        return [float(x) for x in probe.stdout.readline().split()]

    def measure(paths):
        time.sleep(.25)
        peak()
        time.sleep(.3)
        seen=peak()
        print("SUM",paths,seen,flush=True)
        assert len(seen)==2 and max(abs(x-paths*y) for x,y in zip(seen,[.03125,.0625]))<.00001
        assert call("session.status")["playing"]

    def links():
        data=sp.check_output(["jack_lsp","-c"],text=True,timeout=4).splitlines()
        ports={}
        for line in data:
            if line.startswith(" "):ports[port].add(line.strip())
            else:
                port=line
                ports[port]=set()
        return ports

    tracks=["SourceA","SourceB","SourceC"]
    buses=["MixOne","MixTwo"]
    ids={}
    for name in tracks+buses:
        kind="track" if name in tracks else "bus"
        call("console.create",kind=kind,channels=2,count=1,name=name,master=False)
        ids[name]=strip(name)["id"]
        assert strip(name)["patch"]==[]
        if name in tracks:
            call("console.monitor",route=ids[name],choice=1,scope="single",routes=[])

    call("workspace.connections",enabled=True,sources="devices",targets="tracks",row=0,column=0)
    key("F5")
    time.sleep(.55)
    def cell(source,target,ch,on=True,change=True):
        def bank(name):
            return "tracks" if name in tracks else "buses" if name in buses else "devices"
        def caption(name):
            return name if bank(name)=="devices" else f"{name}  ·  {ch+1}"
        grid=dict(enabled=True,sources=bank(source),targets=bank(target),row=0,column=0)
        data=call("workspace.connections",**grid)["connections"]
        a,b=caption(source),caption(target)
        assert a in data["sources_list"] and b in data["targets_list"],data
        grid.update(row=data["sources_list"].index(a),column=data["targets_list"].index(b))
        state=call("workspace.connections",**grid)["connections"]
        assert state["connected"]==(not on if change else on),state
        if change:
            key("Return")
            wait_view(lambda v:v["connections"] and v["connections"]["connected"]==on)

    incoming=["SumProbe:capture_L","SumProbe:capture_R"]
    outputs=["SumProbe:left","SumProbe:right"]
    paths=[(tracks[0],buses[0]),(tracks[0],buses[1]),(tracks[1],buses[0]),(tracks[2],buses[1])]
    for i,src in enumerate(incoming):
        for name in tracks:cell(src,name,i)
    shot("three-taps")
    for a,b in paths:
        for i in range(2):cell(a,b,i)
    shot("common-buses")
    for i,out in enumerate(outputs):
        for name in buses:cell(name,out,i)
    shot("two-mixes")
    wired=links()
    for i in range(2):
        assert wired[incoming[i]]=={f"DAW Lab:{name}/audio_in {i+1}" for name in tracks}
        assert wired[outputs[i]]=={f"DAW Lab:{name}/audio_out {i+1}" for name in buses}
        assert wired[f"DAW Lab:SourceA/audio_out {i+1}"]=={f"DAW Lab:{name}/audio_in {i+1}" for name in buses}
    print("PASS two physical sources to three tracks, one to two buses, both to the same stereo sinks",flush=True)
    key("Escape")
    call("transport.seek",frame=112000)
    call("transport.play",playing=True)
    wait_for(playing=True)
    measure(4)
    patch=dict(route=ids[tracks[0]],out=0,target=ids[buses[0]],count=2,type="audio",
               mode="remove",old_target="",old_in=0,**{"in":0})
    call("console.patch_bank",**patch)
    assert invoke("console.patch",route=ids[buses[1]],target=ids[tracks[0]],out=0,enabled=True,**{"in":0})["isError"]
    measure(3)
    for i in range(2):
        cell(tracks[0],buses[0],i,False,False)
        cell(tracks[0],buses[1],i,True,False)
    key("Escape")
    call("edit.undo")
    measure(4)
    call("edit.redo")
    measure(3)
    call("transport.play",playing=False)
    wait_for(playing=False)
    call("session.save")
    probe.communicate("q",timeout=4)
    reopen()
    for name in tracks:
        expected=sorted([i,ids[b],i] for a,b in paths[1:] if a==name for i in range(2))
        assert sorted(strip(name)["patch"])==expected
    print("PASS measured sum, live removal, rejected cycle, undo/redo and native reopen",flush=True)
