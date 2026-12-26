# SPDX-License-Identifier: GPL-3.0-or-later
"""IO-05. Three creation policies. Only inside the private PipeWire graph."""
import subprocess as sp
from pathlib import Path
import time
import xml.etree.ElementTree as ET


def exercise(call,invoke,key,click,wait_view,page,view,shot,reopen):
    assert Path.cwd()==Path("/test") and not Path("/dev/snd").exists()

    def strip(name):
        return next(r for r in call("console.snapshot")["strips"] if r["name"]==name)

    def wires(name,n):
        lines=sp.check_output(["jack_lsp","-c"],text=True,timeout=4).splitlines()
        result=[]
        for i in range(1,n+1):
            port=f"DAW Lab:{name}/audio_out {i}"
            j=lines.index(port)+1
            targets=[]
            while j<len(lines) and lines[j].startswith(" "):
                targets.append(lines[j].strip())
                j+=1
            result.append(sorted(targets))
        return result

    key("F4")
    page("mixer")
    click(1110,583,3)
    shot("channel-pairs")
    assert view()["new_channels"]["master"]
    key("Tab")
    for letter in "direct":key(letter)
    click(1255,632)
    shot("channel-direct")
    selected=view()["new_channels"]
    assert not selected["master"] and selected["name"]=="direct" and "ports" not in selected,selected
    key("Return")
    wait_view(lambda v:not v["new_channels"])
    time.sleep(.5)
    direct=strip("direct")
    original=wires("direct",2)
    print("PAIR",original,flush=True)
    assert direct["outputs"]==2 and direct["patch"]==[] and all(len(w)==1 for w in original)
    assert all(not w[0].startswith("DAW Lab:") for w in original)
    assert original[0][0].split(":")[0]==original[1][0].split(":")[0]
    assert original[0]!=original[1]
    call("console.output_count",route=direct["id"],count=3)
    assert wires("direct",3)==original+[[]]
    call("edit.undo")
    assert wires("direct",2)==original
    assert invoke("edit.undo")["isError"] and wires("direct",2)==original
    print("PASS explicitly selected JACK pair, third channel silent and Undo protects connections",flush=True)
    for name,connect in [("dry",False),("mix",True)]:
        call("console.create",kind="track",channels=2,count=1,name=name,master=connect)
    assert not strip("dry")["patch"] and wires("dry",2)==[[],[]]
    assert len(strip("mix")["patch"])==2 and all(len(w)==1 and w[0].startswith("DAW Lab:") for w in wires("mix",2))
    call("session.save")
    saved=reopen()
    hints=ET.parse(saved).findall(".//Route[@name='direct']/Extra/RadourPortHints/Hint")
    assert sorted(h.get("name") for h in hints)==sorted(w[0] for w in original)
    assert wires("direct",2)==[[],[]] and wires("dry",2)==[[],[]] and len(strip("mix")["patch"])==2
    print("PASS no auto-patch on reopen, intact master links and explicit manual routing",flush=True)
