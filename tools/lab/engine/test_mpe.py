# SPDX-License-Identifier: GPL-3.0-or-later
"""MPE note edits on one native, linked MidiModel. Private fixture only."""
from pathlib import Path
import select
import subprocess as sp
import time
import xml.etree.ElementTree as ET


def exercise(call,invoke,view,wait_for,completed,smf,key,click,control,shot,
             app,children,launch,references,width,height):
    assert Path.cwd()==Path("/test") and not Path("/dev/snd").exists()

    def clips():
        return call("music.snapshot")["clips"]

    original=clips()[0]
    cid=original["id"]
    assert original["start"]==0 and original["length"]>=7200

    def clip():
        return next(c for c in clips() if c["id"]==cid)

    def state():
        c=clip()
        return c["notes"],c["cc"],c.get("expression",[]),c.get("programs",[])

    def edit(mode,before,after,zone="lower"):
        call("music.mpe",clip=cid,mode=mode,before=before,after=after,zone=zone)

    def reject(mode,before,after,zone="lower"):
        old=state()
        rev=view()["revision"]
        assert invoke("music.mpe",clip=cid,mode=mode,before=before,after=after,zone=zone)["isError"],(mode,before,after)
        assert view()["revision"]==rev and state()==old

    a=[1010,61,720,92,1,55]
    b=[960,72,960,78,2,36]
    moved=[2400,65,1440,92,3,55]
    duplicate=[4080,67,720,90,4,55]
    reject("insert",[],[[960,83,960,78,0,45]])
    reject("insert",[],[[960,83,960,78,15,45]],"upper")
    edit("insert",[],[a,b])
    for kind,tick,value,ch,n in [("pitch",1010,9001,1,-1),("pitch",1020,8600,1,-1),
                                  ("pressure",1100,74,1,-1),("poly",1320,79,1,61),
                                  ("poly",1320,34,1,62),("pitch",1730,8192,1,-1),
                                  ("pitch",1020,6400,2,-1),("pressure",1100,96,2,-1),
                                  ("pitch",4150,8192,15,-1)]:
        call("music.expression",clip=cid,kind=kind,tick=tick,channel=ch,key=n,value=value)
    for channel,tick,cc,value in [(1,1250,74,101),(1,1251,1,77),(2,1250,74,109)]:
        call("music.cc",clip=cid,channel=channel,tick=tick,controller=cc,value=value)
    call("music.program",clip=cid,tick=1110,channel=1,program=23,bank_msb=4,bank_lsb=7)
    before=state()
    assert a in before[0] and b in before[0] and len(before[2])==9
    reject("change",[a],[[1010,61,720,92,2,55]]) # another pitch owns that channel
    reject("change",[a],[[1870,61,720,92,1,50]]) # release velocity
    reject("change",[a],[[4080,62,720,92,15,55]]) # stray pitch bend
    reject("change",[a],[[2110,61,10,92,4,55]]) # two bends collapse on one tick
    reject("copy",[a],[[1010,62,720,92,1,55]]) # copies leave the original in place
    reject("copy",[a,b],[[2100,61,720,92,4,55],[2150,70,480,78,4,36]])
    reject("change",[[1010,61,720,93,1,55]],[moved])
    call("music.add",clip=cid,tick=1100,key=69,channel=1,length=180,velocity=91)
    reject("remove",[a],[])
    call("edit.undo")
    assert state()==before
    call("transport.play",playing=True)
    wait_for(playing=True)
    reject("change",[a],[moved])
    call("transport.play",playing=False)
    wait_for(playing=False)
    print("PASS master channels, overlaps, existing events, note identity, resolution and transport guards",flush=True)

    def assert_voice(n):
        notes,cc,expr,programs=state()
        t,p,length,_,ch,_=n
        at=lambda dt:t+dt*length//720
        assert n in notes and b in notes
        for e in [[t,"pitch",9001,ch,-1],[at(10),"pitch",8600,ch,-1],
                  [at(90),"pressure",74,ch,-1],[at(310),"poly",79,ch,p],
                  [1730,"pitch",8192,1,-1],[1320,"poly",34,1,62],
                  [1020,"pitch",6400,2,-1],[1100,"pressure",96,2,-1]]:
            assert e in expr,(e,expr)
        assert [at(240),74,101,ch] in cc and [1251,1,77,1] in cc and [1250,74,109,2] in cc
        assert programs==before[3]

    # Swap the channels of two concurrent voices in a single change.
    swap_a=[*a[:4],2,55]
    # The reset at 1730 belongs to neither original voice. Moving
    # the longer note over that reset must be rejected, too.
    reject("change",[a,b],[swap_a,[*b[:4],1,36]])
    swap_b=[770,*b[1:4],1,36]
    edit("change",[a,b],[swap_a,swap_b])
    swapped=state()
    assert swap_a in swapped[0] and swap_b in swapped[0]
    assert [1020,"pitch",8600,2,-1] in swapped[2] and [830,"pitch",6400,1,-1] in swapped[2]
    assert [1250,74,101,2] in swapped[1] and [1060,74,109,1] in swapped[1]
    call("edit.undo")
    assert state()==before
    edit("change",[a],[moved])
    assert_voice(moved)
    after=state()
    assert len(after[2])==9 and [1250,74,101,1] not in after[1]
    call("edit.undo")
    assert state()==before
    call("edit.redo")
    assert state()==after
    edit("copy",[moved],[duplicate],"upper")
    assert_voice(duplicate)
    assert_voice(moved)
    copied=state()
    edit("remove",[duplicate],[],"upper")
    assert state()==after
    call("edit.undo")
    assert state()==copied
    call("edit.undo")
    assert state()==after
    call("edit.undo")
    assert state()==before
    call("music.mpe_quantize",clip=cid,before=[a],zone="lower",start=True,end=False,
         start_grid=480,end_grid=480,threshold=0,strength=100,swing=0)
    quantized=next(n for n in clip()["notes"] if n[4]==1)
    assert quantized[0]==960,quantized
    assert_voice(quantized)
    call("edit.undo")
    assert state()==before
    print("PASS MPE copy, stretch, pitch, channel, delete, quantize, unrelated controls, atomic undo/redo",flush=True)

    key("F8")
    time.sleep(.45)
    call("workspace.piano_selection",clip=cid,notes=[a],tools=False)
    click(260,198)
    def roll():
        return view()["piano"]

    def shortcut(k):
        control(True)
        key(k)
        control(False)
        time.sleep(.25)

    click(360,442) # MPE lower
    click(433,365) # color by channel
    shot("mpe-channels")
    assert roll()["channel_colors"] and roll()["mpe"]=="lower",roll()
    click(398,262) # target 3, occupied by b
    click(430,392)
    time.sleep(.35)
    assert state()==before and roll()["notes"]==[a],roll()
    click(260,198)
    click(474,262) # target 4
    click(430,392)
    time.sleep(.35)
    transferred=[1010,61,720,92,3,55]
    assert_voice(transferred)
    assert roll()["notes"]==[transferred],roll()
    click(260,198)
    click(274,365)
    key("Escape")
    shortcut("a")
    assert roll()["solo_channel"] and roll()["notes"]==[transferred],roll()
    shot("mpe-one-member")
    key("Right")
    shifted=[1490,*transferred[1:]]
    assert_voice(shifted)
    assert roll()["notes"]==[shifted],roll()
    key("Down")
    lowered=[1490,60,*shifted[2:]]
    assert_voice(lowered)
    shortcut("d")
    copy=[2450,*lowered[1:]]
    assert_voice(copy)
    key("Delete")
    assert_voice(lowered)
    assert copy not in clip()["notes"]
    for _ in range(5):call("edit.undo")
    assert state()==before
    call("workspace.piano_selection",clip=cid,notes=[a],tools=False)
    key("q")
    assert_voice(quantized)
    call("edit.undo")
    assert state()==before
    print("PASS GPUI channel move and conflict, channel colors, isolated Ctrl+A, arrow, copy, delete and Q",flush=True)
    edit("change",[a],[moved])
    assert state()==after
    call("export.midi",start=0,end=192000,label="MPE",routes=[original["track"]])
    selected=[e for e in smf(completed()) if (e[1]&15)==3]
    print("RESULT MPE bytes",selected[:18],flush=True)
    expected=[(2400,147,65,92),(2400,227,41,70),(2420,227,24,67),(2580,211,74),
              (2880,179,74,101),(3020,163,65,79),(3840,131,65,55)]
    assert sorted(selected)==sorted(expected),(len(selected),selected[:12])
    call("edit.undo")
    assert state()==before
    call("edit.redo")
    assert state()==after
    click(width-17,14)
    assert app.wait(timeout=20)==0
    saved,=set(Path("exports").glob("dawlab-*/Studio/Studio.ardour"))-references
    styles={i.get("parameter"):i.get("style") for i in ET.parse(saved).iter("InterpolationStyle")}
    for name in ("midi-pitch-bender-3","midi-channel-pressure-3","midicc-3-74","midi-note-pressure-3-65"):
        assert styles.get(name)=="Discrete",(name,styles)
    Path("mpe.lua").write_text("""
        local id="%s"
        local function clip()
            for _,c in ipairs(daw.music.snapshot({}).clips) do
                if c.id==id then return c end
            end
        end
        local c=clip()
        assert(#c.expression==9 and #c.programs==1)
        local a
        for _,n in ipairs(c.notes) do if n[5]==3 then a=n end end
        assert(a[1]==2400 and a[2]==65 and a[6]==55)
        daw.music.mpe({clip=id,zone="lower",mode="change",before={a},after={{1010,61,720,92,1,55}}})
        local function poly()
            for _,e in ipairs(clip().expression) do
                if e[2]=="poly" and e[3]==79 then return {e[1],e[4],e[5]} end
            end
        end
        local p=poly()
        assert(p[1]==1320 and p[2]==1 and p[3]==61)
        daw.edit.undo({})
        p=poly()
        assert(p[1]==3020 and p[2]==3 and p[3]==65)
        return 81
    """ % cid)
    script=sp.Popen(launch[:3]+[str(saved.absolute()),"--live","--lua","/test/mpe.lua"],
                    stdout=sp.PIPE,text=True)
    children.append(script)
    assert select.select([script.stdout],[],[],15)[0]
    assert float(script.stdout.readline())==81
    time.sleep(.5)
    click(width-17,14)
    assert script.wait(timeout=20)==0
    print("PASS MPE SMF bytes, immediate close, Lua reopen, reverse move and undo",flush=True)
