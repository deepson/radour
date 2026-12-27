# SPDX-License-Identifier: GPL-3.0-or-later
"""IO-04. Run in the private --workspace --port-groups fixture."""
from pathlib import Path
import json
import subprocess as sp
import time
import xml.etree.ElementTree as ET


def exercise(call,invoke,key,click,shot,children,restart):
    assert Path.cwd()==Path("/test") and not Path("/dev/snd").exists()

    def wiring(route,side,n):
        lines=sp.check_output(["jack_lsp","-c"],text=True,timeout=4).splitlines()
        result=[]
        for i in range(1,n+1):
            port=f"DAW Lab:{route}/audio_{side} {i}"
            j=lines.index(port)+1
            targets=[]
            while j<len(lines) and lines[j].startswith(" "):
                targets.append(lines[j].strip())
                j+=1
            result.append(sorted(targets))
        return result

    def track(name):
        call("console.create",kind="track",channels=8,count=1,name=name,master=False)
        time.sleep(.5)
        assert wiring(name,"in",8)==[[]]*8

    def select(name,inputs,channel=1):
        grid=dict(enabled=True,sources="devices" if inputs else "tracks",targets="tracks" if inputs else "devices",row=0,column=0)
        call("workspace.connections",**grid)
        key("F5")
        time.sleep(.45)
        info=call("workspace.status")["connections"]
        axis="targets_list" if inputs else "sources_list"
        grid["column" if inputs else "row"]=info[axis].index(f"{name}  ·  {channel}")
        call("workspace.connections",**grid)
        key("g")
        time.sleep(.4)
        return info["sources_list" if inputs else "targets_list"]

    def name(text):
        for char in text:key(char)
        key("Return")
        time.sleep(.4)

    def apply():
        click(1260,689)
        time.sleep(.5)

    track("Bank")
    inputs=select("Bank",True)
    assert len(inputs)==8,inputs
    shot("bundle-inputs")
    for j in range(8):click(880,407+24*j)
    click(1294,431)
    name("eight")
    shot("bundle-order")
    profile,=Path("home").rglob("port-groups-v1.json")
    saved=json.loads(profile.read_text())
    reordered=[inputs[1],inputs[0],*inputs[2:]]
    print("ORDER",saved,flush=True)
    assert saved["items"]==[dict(name="eight",input=True,midi=False,ports=reordered)]
    assert wiring("Bank","in",8)==[[]]*8
    apply()
    assert wiring("Bank","in",8)==[[p] for p in reordered]
    assert not invoke("workspace.record_target",route=next(r["id"] for r in call("console.snapshot")["strips"] if r["name"]=="Bank"))["isError"]
    key("Escape")
    print("PASS named eight-input bank, reordered physical channels, recordable",flush=True)
    baseline=wiring("Ника","out",2)
    outputs=select("Ника",False)
    assert len(outputs)>=2
    for i in range(2):click(880,407+24*i)
    name("pair")
    apply()
    shot("bundle-outputs")
    assert wiring("Ника","out",2)==[sorted([*previous,outputs[i]]) for i,previous in enumerate(baseline)]
    assert len(json.loads(profile.read_text())["items"])==2
    apply()
    assert wiring("Ника","out",2)==baseline
    key("Escape")
    print("PASS stereo output group leaves original internal bus intact",flush=True)

    # Keep a group containing an app that will not exist in session two.
    probe=sp.Popen(["/keyprobe"],stdin=sp.PIPE,stdout=sp.PIPE,text=True)
    children.append(probe)
    assert probe.stdout.readline().strip()=="ready"
    ports=select("Bank",True)
    pos=ports.index("KeyProbe:capture_key")
    for i in [pos,(pos+1)%len(ports)]:click(880,407+24*i)
    name("partial")
    key("Escape")
    probe.communicate("q",timeout=4)
    restart()
    track("Other")
    assert select("Other",True)==inputs
    click(632,429)
    shot("bundle-missing")
    apply()
    assert wiring("Other","in",8)==[[]]*8
    click(632,407)
    assert wiring("Other","in",8)==[[]]*8
    apply()
    assert wiring("Other","in",8)==[[p] for p in reordered]
    key("Escape")
    print("PASS profile shared across two fresh sessions, missing port prevents any partial patch",flush=True)

    # A second JACK client edits one wire while the bank menu is open.
    # A stale click must not undo their edit or change the other seven.
    key("Escape")
    key("F3")
    tid=next(r["id"] for r in call("console.snapshot")["strips"] if r["name"]=="Other")
    call("workspace.select",route=tid)
    call("workspace.lane",route=tid,height=112,narrow=False,visible=True)
    time.sleep(.5)
    click(42,189)
    shot("bank-open")
    rev=call("workspace.status")["revision"]
    sp.run(["jack_disconnect",reordered[0],"DAW Lab:Other/audio_in 1"],check=True,timeout=5)
    click(160,254)
    time.sleep(.5)
    assert wiring("Other","in",8)==[[],*[[p] for p in reordered[1:]]]
    status=call("workspace.status")
    assert status["revision"]==rev and "Входы изменились" in status["notice"],status["notice"]
    # Reopen the quick picker and apply the explicit group using the
    # refreshed snapshot. The old direct assignments must be gone.
    click(42,189)
    shot("bank-refreshed")
    click(160,254)
    time.sleep(.5)
    assert wiring("Other","in",8)==[[p] for p in inputs],wiring("Other","in",8)
    click(42,189)
    click(160,254)
    time.sleep(.5)
    assert wiring("Other","in",8)==[[]]*8
    print("PASS stale quick group rejected without partial changes, refreshed group applied and cleared",flush=True)

    # Keep only the offline label for the independent, externally removed
    # link, never an old direct assignment explicitly replaced by the bank.
    call("session.save")
    route,=[r for p in Path("exports").glob("dawlab-*/Studio/Studio.ardour")
            for r in ET.parse(p).findall(f'Routes/Route[@id="{tid}"]') if r.get("name")=="Other"]
    hints=route.findall("Extra/RadourPortHints/Hint")
    assert [(h.get("channel"),h.get("name")) for h in hints]==[("0",reordered[0])]
    src=next(t["id"] for t in call("console.snapshot")["strips"] if t["name"]=="Ника")
    call("console.patch",route=src,out=0,target=tid,**{"in":7},enabled=True)
    before=wiring("Other","in",8)
    assert before[7] and not any(before[:7])
    rev=call("workspace.status")["revision"]
    click(42,189)
    time.sleep(.45)
    click(160,254)
    time.sleep(.45)
    assert call("workspace.status")["revision"]==rev
    assert wiring("Other","in",8)==before
    call("edit.undo")
    assert wiring("Other","in",8)==[[]]*8
    print("PASS replaced hints cleared, independent offline label retained, last internal input and undo protected",flush=True)
