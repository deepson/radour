# SPDX-License-Identifier: GPL-3.0-or-later
"""IO-07/10. Use --workspace --external-send inside test_live_ui's private JACK graph."""
from pathlib import Path
import subprocess as sp
import time
import xml.etree.ElementTree as ET


def exercise(call,invoke,key,click,wait_for,page,shot,voice,reopen,children):
    assert Path.cwd()==Path("/test") and not Path("/dev/snd").exists()

    probe=sp.Popen(["/keyprobe","--pair"],stdin=sp.PIPE,stdout=sp.PIPE,text=True)
    children.append(probe)
    assert probe.stdout.readline().strip()=="ready"
    def mixer():
        key("F4")
        page("mixer")
        key("a",alt=True,shift=True)
        key("F5")
        time.sleep(.45)
        grid=call("workspace.connections",enabled=True,sources="tracks",targets="apps",row=0,column=0)["connections"]
        assert grid["targets_list"][:2]==["AuxMeter:left","AuxMeter:right"],grid
        key("Escape")
        time.sleep(.5)

    def peak():
        probe.stdin.write("p")
        probe.stdin.flush()
        return list(map(float,probe.stdout.readline().split()))

    def signal():
        call("transport.seek",frame=112000)
        time.sleep(.28)
        peak()
        call("transport.play",playing=True)
        wait_for(playing=True)
        time.sleep(1.35)
        high=peak()
        call("transport.play",playing=False)
        wait_for(playing=False)
        time.sleep(.3)
        return high

    def wiring():
        lines=sp.check_output(["jack_lsp","-c"],text=True,timeout=4).splitlines()
        result=[]
        for port in ["AuxMeter:left","AuxMeter:right"]:
            j=lines.index(port)+1
            targets=[]
            while j<len(lines) and lines[j].startswith(" "):
                targets.append(lines[j].strip())
                j+=1
            result.append(targets)
        return result

    route=voice()["id"]
    initial=voice()["patch"]
    mixer()
    call("console.gain",route=route,value=1.)
    call("console.send_external",route=route,post=True)

    def slot():
        p,=[s for s in voice()["slots"] if s["aux"] and s["aux"]["target"].startswith("JACK:")]
        assert "jack" not in p["aux"] and "AuxMeter" not in str(p)
        return p

    arg=dict(route=route,slot=slot()["id"])
    initial_send=slot()["aux"]
    print("EXTERNAL",initial_send,flush=True)
    assert initial_send["gain"]==0 and wiring()==[[],[]]
    call("edit.undo")
    assert not any(s["aux"] for s in voice()["slots"])
    call("edit.redo")
    assert slot()["id"]==arg["slot"] and slot()["aux"]==initial_send and wiring()==[[],[]]
    shot("external-ready")
    click(340,455,3)
    shot("external-list")
    click(488,665)
    time.sleep(.5)
    connected=wiring()
    print("WIRE",connected,flush=True)
    assert all(len(ports)==1 for ports in connected)
    assert invoke("edit.undo")["isError"] and wiring()==connected
    assert invoke("console.send_remove",**arg)["isError"] and wiring()==connected
    assert voice()["patch"]==initial
    print("PASS silent send, disconnected Undo/Redo, protected live external connections",flush=True)
    call("console.send_link",**arg,enabled=False)
    call("console.send_pan",**arg,value=0.)
    call("console.send_gain",**arg,value=.5)
    for post,name in [(False,"Hall"),(True,"Echo")]:
        call("console.create",kind="bus",channels=2,count=1,name=name,master=True)
        dest=next(r["id"] for r in call("console.snapshot")["strips"] if r["name"]==name)
        call("console.send",route=route,target=dest,post=post)
        other=next(s["id"] for s in voice()["slots"] if s["aux"] and s["aux"]["target"]==dest)
        call("console.send_gain",route=route,slot=other,value=.25)
    assert len([s for s in voice()["slots"] if s["aux"]])==3
    normal=signal()
    call("console.gain",route=route,value=.25)
    quiet=signal()
    call("console.send_place",**arg,post=False)
    call("console.send_pan",**arg,value=1.)
    pre=signal()
    print("RESULT external post, quiet post, pre",normal,quiet,pre,flush=True)
    assert normal[0]>.001 and max(normal[1],quiet[1],pre[0])<1.e-6
    assert abs(quiet[0]/normal[0]-.25)<.02 and abs(pre[1]/normal[0]-1.)<.02
    assert voice()["patch"]==initial
    call("session.save")
    print("PASS external send moved past fader, independent pan and level, two parallel Aux",flush=True)
    saved=reopen()
    hints=ET.parse(saved).findall(".//Processor/Extra/RadourPortHints/Hint")
    assert sorted(h.get("name") for h in hints)==["AuxMeter:left","AuxMeter:right"]
    assert wiring()==[[],[]]
    assert slot()["id"]==arg["slot"] and slot()["aux"]["panning"]["position"]==1.
    assert slot()["aux"]["gain"]==.5
    # Submit Undo as soon as removal acknowledges. Polling the graph here
    # would mask a race with deferred JACK port destruction.
    for _ in range(12):
        call("console.send_remove",**arg)
        call("edit.undo")
        assert slot()["id"]==arg["slot"] and wiring()==[[],[]]
        assert slot()["aux"]["panning"]["position"]==1. and slot()["aux"]["gain"]==.5
    print("PASS 12 immediate external send removals and undo with preserved IDs, pan and gain",flush=True)
    probe.communicate("q",timeout=4)
    print("PASS external send reopened with labels, no automatic JACK connection, removal and undo",flush=True)
