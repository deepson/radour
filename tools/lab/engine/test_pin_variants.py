# SPDX-License-Identifier: GPL-3.0-or-later
"""PIN-01/02/03/10. Use --workspace --pin-variants in test_live_ui.py."""
from pathlib import Path
import subprocess as sp
import time


def exercise(call,invoke,console,view,key,wait_for,page,click,double,shot,control):
    assert Path.cwd()==Path("/test") and not Path("/dev/snd").exists()

    def strip(name):
        return next(r for r in console() if r["name"]==name)

    def effects(name):
        return [s for s in strip(name)["slots"] if s["kind"]=="fx"]

    def add(name,width):
        call("console.create",kind="track",channels=width,count=1,name=name,master=width<=2)
        return strip(name)["id"]

    def insert(route,uri="a-comp"):
        call("console.insert",route=route,uri="urn:ardour:"+uri,post=False)

    def shape(name):
        return [(s["instances"],s["inputs"],s["outputs"],s["pins"]["strict"],
                 s["pins"]["incoming"],s["pins"]["outgoing"]) for s in effects(name)]

    def strict(name,width):
        route=add(name,width)
        patch=strip(name)["patch"]
        insert(route)
        insert(route,"a-reverb")
        def mode(enabled):
            call("console.strict_io",route=route,enabled=enabled)
            assert strip(name)["patch"]==patch and strip(name)["outputs"]==2
        mode(False)
        flexible=shape(name)
        print("FLEX",name,flexible,flush=True)
        assert flexible[0][:4]==(width,width,width,False) and flexible[1][:4]==(1,width,2,False)
        assert flexible[1][4:]==([[0,width-1]],[[0,1]])
        mode(True)
        fixed=shape(name)
        print("STRICT",name,fixed,flush=True)
        assert fixed[0][:4]==(width,width,width,True) and fixed[1][:4]==(1,width,width,True)
        assert fixed[1][4:]==([[0,1 if width==2 else None]],[[0,1 if width==2 else None]])
        call("edit.undo")
        assert shape(name)==flexible
        call("edit.redo")
        assert shape(name)==fixed
        mode(False)
        assert shape(name)==flexible
        effect=dict(route=route,slot=effects(name)[1]["id"])
        call("console.pin_wire",**effect,type="audio",path="in",instance=0,pin=0,channel=0,enabled=False)
        changed=shape(name)
        rev=view()["revision"]
        assert invoke("console.strict_io",route=route,enabled=True)["isError"]
        assert shape(name)==changed and view()["revision"]==rev
        call("edit.undo")
        assert shape(name)==flexible
        mode(True)
        return route

    strict("One",1)
    strict("Two",2)
    print("PASS strict mono/stereo maps, undo/redo, hand-edited wiring preserved on refusal",flush=True)
    route=add("Manual",2)
    assert len(strip("Manual")["patch"])==2
    call("console.strict_io",route=route,enabled=False)
    initial=strip("Manual")["patch"]
    def width(n):
        call("console.output_count",route=route,count=n)
        s=strip("Manual")
        assert s["outputs"]==n and s["patch"]==initial
    width(3)
    width(4)
    call("edit.undo")
    assert strip("Manual")["outputs"]==3
    call("edit.redo")
    assert strip("Manual")["outputs"]==4
    other=add("Receiver",2)
    native={"route":route,"out":3,"target":other,"in":1}
    call("console.patch",**native,enabled=True)
    rev=view()["revision"]
    assert invoke("console.output_count",route=route,count=3)["isError"]
    assert view()["revision"]==rev and [3,other,1] in strip("Manual")["patch"]
    call("edit.undo")
    width(3)
    width(2)
    call("console.strict_io",route=route,enabled=True)
    assert invoke("console.output_count",route=route,count=3)["isError"]
    assert strip("Manual")["patch"]==initial
    print("PASS flexible output count, unused added ports, protected live wire, undo/redo and strict rejection",flush=True)
    name="Copies"
    route=add(name,2)
    insert(route)
    target=dict(route=route,slot=effects(name)[0]["id"])
    initial=shape(name)
    for count in (1,2,8,16,32,64):
        call("console.pin_count",**target,count=count)
        assert shape(name)[0][0]==count
    wide=shape(name)
    assert invoke("console.pin_count",**target,count=65)["isError"]
    assert invoke("console.strict_io",route=route,enabled=not wide[0][3])["isError"]
    assert shape(name)==wide
    call("edit.undo")
    assert shape(name)[0][0]==32
    key("space")
    wait_for(playing=True)
    for count in (16,64,0):
        assert invoke("console.pin_count",**target,count=count)["isError"]
    assert shape(name)[0][0]==32
    key("space")
    wait_for(playing=False)
    call("edit.redo")
    assert shape(name)==wide
    call("console.pin_count",**target,count=0)
    call("console.pin_default",**target)
    assert shape(name)==initial
    print("PASS 1/2/8/16/32/64 replicas, 65 rejected, rolling edits blocked with Redo intact",flush=True)
    # Keep the threshold manual. Drawing a curve puts that control into
    # Play, so its live value may change between snapshots independently
    # of a reorder. Verify the whole ratio envelope on a different port.
    for _ in range(2):insert(route)
    ids=[p["id"] for p in effects(name)]
    assert len(set(ids))==3
    for i,slot in enumerate(ids):
        target=dict(route=route,slot=slot)
        call("console.alias",**target,name=f"ACE {i+1}")
        call("console.value",**target,index=4,value=-12.-i*4.)
        call("console.curve_draw",**target,index=3,times=[120000,144000,168000],
             values=[.11+i*.1,.32+i*.1,.53+i*.1])

    def state():
        def stamp(p):
            t=next(c for c in p["controls"] if c["index"]==4)
            ratio=next(c for c in p["controls"] if c["index"]==3)
            assert ratio["automation"]["play"] and not t["automation"]["play"],(ratio,t)
            return p["id"],p["alias"],t["value"],ratio["automation"]["points"]
        return list(map(stamp,effects(name)))

    def check(*expected):
        actual=state()
        assert actual==list(expected),(actual,expected)

    a,b,c=state()
    assert [a[2],b[2],c[2]]==[-12.,-16.,-20.],(a,b,c)
    assert a[3] and a[3]!=b[3] and b[3]!=c[3]
    call("console.place",route=route,slot=c[0],target=b[0])
    check(a,c,b)
    call("edit.undo")
    check(a,b,c)
    call("edit.redo")
    check(a,c,b)
    call("console.remove",route=route,slot=c[0])
    check(a,b)
    call("edit.undo")
    check(a,c,b)
    print("PASS independent IDs, aliases, values and automation after reorder, removal and undo",flush=True)
    key("F4")
    page("mixer")
    time.sleep(.5)
    name="Ника"
    original=shape(name)
    assert original and all(not row[3] for row in original)
    double(350,224)
    time.sleep(.4)
    click(930,66)
    time.sleep(.45)
    click(365,152)
    shot("pins-strict")
    assert all(row[3] for row in shape(name)),(shape(name),view()["notice"])
    call("edit.undo")
    assert shape(name)==original

    # A click on a late replica must target that plugin even if the
    # matching strip input is on another page of the wiring diagram.
    def history(redo=False):
        control(True)
        try:key("z",shift=redo)
        finally:control(False)
        time.sleep(.28)

    voice=dict(route=strip(name)["id"],slot=effects(name)[0]["id"])
    call("console.pin_count",**voice,count=16)
    time.sleep(.4)
    previous=shape(name)
    assert previous[0][0]==16 and previous[0][4][15][0] is None
    key("End")
    shot("pins-end")
    click(966,110)
    key("Home")
    time.sleep(.32)
    click(959,65)
    time.sleep(.4)
    changed=shape(name)
    assert changed[0][4][15][0]==0 and changed[0][4][:15]==previous[0][4][:15],changed
    history()
    assert shape(name)==previous
    history(True)
    assert shape(name)==changed
    history()
    history()
    assert shape(name)==original
    call("console.pin_sidechain",**voice,enabled=True)
    for count in range(2,10):call("console.pin_ports",**voice,count=count)
    time.sleep(.45)
    key("End")
    shot("pins-nine-keys")
    # Second column is now visible at the original right edge.
    click(612,76)
    click(550,110)
    time.sleep(.4)
    assert shape(name)[0][4]==[[0,9]],shape(name)
    history()
    assert shape(name)[0][4]==[[0,1]]
    for _ in range(9):call("edit.undo")
    assert shape(name)==original
    print("PASS End/Home, replica 16, sidechain 9 and Undo/Redo in the pin editor",flush=True)
    key("Escape")
    key("Escape")
    time.sleep(.4)
    before=strip(name)["patch"]
    click(346,977,3)
    shot("output-grid")
    available=sum(r["inputs"] for r in console() if r["name"]!=name)
    top=1036-4-min(558,135+25*max(2,available))
    click(758,top+49)
    shot("output-wider")
    assert strip(name)["outputs"]==3 and strip(name)["patch"]==before,view()["notice"]
    key("Escape")
    call("edit.undo")
    assert strip(name)["outputs"]==2 and strip(name)["patch"]==before
    print("PASS GPUI pin dialog strict toggle and output matrix plus button",flush=True)
    call("session.save")
    return [a[0],c[0],b[0]]


def reopen(launch,saved,ids,children,click,width):
    Path("variants.lua").write_text("""
        local ids={"%s","%s","%s"}
        local aliases={"ACE 1","ACE 3","ACE 2"}
        local thresholds={-12,-20,-16}
        local n,k=0,0
        for _,r in ipairs(daw.console.snapshot({}).strips) do
            if r.name=="One" or r.name=="Two" then
                local width=r.name=="One" and 1 or 2
                assert(r.outputs==2)
                for _,p in ipairs(r.slots) do
                    if p.uri=="urn:ardour:a-reverb" then
                        assert(p.pins.strict and p.outputs==width)
                        n=n+1
                    end
                end
                if width==1 then
                    daw.console.strict_io({route=r.id,enabled=false})
                    daw.edit.undo({})
                end
            elseif r.name=="Copies" then
                for _,p in ipairs(r.slots) do
                    if p.uri=="urn:ardour:a-comp" then
                        k=k+1
                        assert(p.id==ids[k] and p.alias==aliases[k])
                        local found,manual=false,false
                        for _,c in ipairs(p.controls) do
                            if c.index==3 then found=c.automation.play and #c.automation.points>=3 end
                            if c.index==4 then manual=not c.automation.play and c.value==thresholds[k] end
                        end
                        assert(found and manual)
                    end
                end
            end
        end
        assert(n==2 and k==3)
        return 5
    """%tuple(ids))
    script=sp.Popen(launch[:3]+[str(saved.absolute()),"--live","--lua","/test/variants.lua"],stdout=sp.PIPE,text=True)
    children.append(script)
    assert float(script.stdout.readline())==5
    time.sleep(.6)
    click(width-17,14)
    assert script.wait(timeout=12)==0
    print("PASS Lua reopen strict chains and three named automation lists in the saved order",flush=True)
