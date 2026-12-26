# SPDX-License-Identifier: GPL-3.0-or-later
"""IO-07. Independent native stereo auxiliary sends, before and after the fader."""
from pathlib import Path
import subprocess as sp
import time


def exercise(call,invoke,console,view,export,key,page,shot,drag,double):
    assert Path.cwd()==Path("/test") and not Path("/dev/snd").exists()

    def strip(name):
        return next(r for r in console() if r["name"]==name)

    name="Ника"
    route=strip(name)["id"]
    main_pan=strip(name)["pan"]
    call("console.gain",route=route,value=1.)
    def send(dest):
        return next(s for s in strip(name)["slots"] if s["aux"] and s["aux"]["target"]==dest)

    def bus(label,post,value):
        call("console.create",kind="bus",channels=2,count=1,name=label,master=True)
        dest=strip(label)["id"]
        call("console.send",route=route,target=dest,post=post)
        slot=send(dest)
        print("AUX",label,slot["aux"],flush=True)
        address=dict(route=route,slot=slot["id"])
        call("console.send_gain",**address,value=.5)
        call("console.send_link",**address,enabled=True)
        info=send(dest)["aux"]["panning"]
        assert info["linked"] and not info["writable"]
        rev=view()["revision"]
        assert invoke("console.send_pan",**address,value=value)["isError"]
        assert strip(name)["pan"]==main_pan and view()["revision"]==rev
        call("console.send_link",**address,enabled=False)
        call("console.send_pan",**address,value=value)
        current=send(dest)["aux"]
        assert current["panning"]==dict(position=value,writable=True,linked=False)
        assert strip(name)["pan"]==main_pan
        call("console.send_link",**address,enabled=True)
        call("edit.undo")
        assert send(dest)["aux"]==current,(send(dest)["aux"],current)
        call("edit.redo")
        assert send(dest)["aux"]["panning"]["linked"]
        call("edit.undo")
        return dest,address

    left,a=bus("Left",False,0.)
    right,b=bus("Right",True,1.)
    state=send(left)["aux"]
    call("console.send_place",**a,post=True)
    call("edit.undo")
    assert send(left)["aux"]==state
    call("console.send_remove",**a)
    call("edit.undo")
    assert send(left)["id"]==a["slot"] and send(left)["aux"]==state,(state,send(left)["aux"])
    key("F4")
    page("mixer")
    shot("independent-pans")
    drag(391,446,427,446,steps=4)
    time.sleep(.5)
    position=send(left)["aux"]["panning"]["position"]
    assert abs(position-.3)<.01,(position,view()["notice"])
    assert send(right)["aux"]["panning"]["position"]==1. and strip(name)["pan"]==main_pan
    call("edit.undo")
    assert send(left)["aux"]==state
    double(391,504)
    time.sleep(.45)
    assert send(right)["aux"]["panning"]["position"]==.5
    call("edit.undo")
    assert send(right)["aux"]["panning"]["position"]==1.
    print("PASS GPUI horizontal drag, separate controls and double-click to center",flush=True)
    print("PASS unlinked native panners, refusal while linked, removal and Undo/Redo",flush=True)

    def peak(label,dest,channel):
        data=export(label,dest)
        assert len(data)==768000
        active=max(map(abs,data[channel::2]))
        other=max(map(abs,data[1-channel::2]))
        print("RESULT",label,active,other,flush=True)
        assert active>.00001 and other<1.e-6
        return active

    pre=peak("Before",left,0)
    post=peak("After",right,1)
    call("console.gain",route=route,value=.25)
    assert abs(peak("QuietBefore",left,0)/pre-1.)<.001
    assert abs(peak("QuietAfter",right,1)/post-.25)<.001
    assert strip(name)["pan"]==main_pan
    call("session.save")
    print("PASS opposite sides isolated, fader change affects post-fader stem only",flush=True)
    return a["slot"],b["slot"]


def reopen(launch,saved,ids,children,click,width):
    Path("pans.lua").write_text("""
        local expect={["%s"]=0,["%s"]=1}
        local n=0
        for _,r in ipairs(daw.console.snapshot({}).strips) do
            for _,s in ipairs(r.slots) do
                local value=expect[s.id]
                if value~=nil then
                    local p=s.aux.panning
                    assert(p.position==value and p.writable and not p.linked)
                    n=n+1
                    daw.console.send_pan({route=r.id,slot=s.id,value=.5})
                    daw.edit.undo({})
                end
            end
        end
        assert(n==2)
        return n
    """%ids)
    script=sp.Popen(launch[:3]+[str(saved.absolute()),"--live","--lua","/test/pans.lua"],stdout=sp.PIPE,text=True)
    children.append(script)
    assert float(script.stdout.readline())==2
    time.sleep(.6)
    click(width-17,14)
    assert script.wait(timeout=12)==0
    print("PASS Lua reopen and independent send pan undo",flush=True)
