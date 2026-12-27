# SPDX-License-Identifier: GPL-3.0-or-later
"""ROLL-04/05/07 on the private Studio fixture."""
from pathlib import Path
import select
import subprocess as sp
import time


def exercise(call,view,key,click,control,drag,shot,app,children,launch,references,width,height):
    assert Path.cwd()==Path("/test") and not Path("/dev/snd").exists()

    def part():
        return call("music.snapshot")["clips"][0]

    def rows():
        return part()["notes"]

    def pick(notes):
        call("workspace.piano_selection",clip=cid,notes=notes,tools=False)

    def piano():
        return view()["piano"]

    def change(n,**fields):
        names=["tick","pitch","length","velocity","channel","release"]
        return [fields.get(name,n[i]) for i,name in enumerate(names)]

    key("F8")
    time.sleep(.5)
    cid=part()["id"]
    before=rows()
    lead=[n for n in before if n[0]<=2880 and n[1]>=60]
    assert len(lead)==4
    pick(lead)
    old=view()["revision"]
    control(1,b"Alt_L")
    drag(274,height-109,892,height-137,steps=9)
    control(0,b"Alt_L")
    print("RESULT ramp",piano()["notes"],view()["revision"]-old,flush=True)
    shot("notes-ramp")
    assert view()["revision"]==old+1
    ramp=piano()["notes"]
    lo,hi=ramp[0][3],ramp[-1][3]
    assert (lo,hi)==(41,98),(lo,hi)
    expected=[change(n,velocity=round(lo+(hi-lo)*n[0]/2880)) if n in lead else n for n in before]
    assert rows()==expected,(rows(),expected)
    call("edit.undo")
    assert rows()==before
    call("edit.redo")
    assert rows()==expected
    call("edit.undo")
    print("PASS Alt-drag across selected onsets, background chord intact, one undo and redo",flush=True)
    pick([lead[0]])
    click(230,height-68)
    shot("notes-inspector")
    key("Up")
    key("Return")
    time.sleep(.2)
    assert rows()==[change(n,velocity=n[3]+1) if n==lead[0] else n for n in before],rows()
    call("edit.undo")
    def panel(notes):
        pick(notes)
        click(230,height-68)

    def number(x,value):
        click(x,height-138)
        for digit in str(value):key(digit)

    def apply():
        key("Return")
        time.sleep(.25)

    def undo():
        call("edit.undo")
        assert rows()==before

    # Click a different row, then edit all five numeric fields. The
    # read-only release velocity is carried directly from the source.
    panel([lead[0]])
    click(490,height-296)
    for x,value in [(250,1132),(345,65),(435,642),(530,102),(627,8)]:
        number(x,value)
    assert rows()==before
    shot("notes-fields")
    apply()
    edited=change(lead[1],tick=1132,pitch=65,length=642,velocity=102,channel=7)
    assert rows()==[edited if n==lead[1] else n for n in before],rows()
    undo()
    panel([lead[0]])
    click(490,height-296)
    click(538,height-388)
    assert sorted(piano()["notes"])==[n for n in before if n[1]==63 and n[4]==0],piano()
    panel([lead[0]])
    click(644,height-388)
    click(490,height-340)
    key("Down")
    apply()
    n=before[7]
    assert rows()==[change(r,velocity=n[3]-1) if r==n else r for r in before],rows()
    undo()
    panel([lead[0]])
    key("Up")
    call("music.notes",clip=cid,mode="change",before=[lead[1]],after=[edited])
    rev=view()["revision"]
    apply()
    assert view()["revision"]==rev and edited in rows() and lead[0] in rows()
    undo()
    panel([lead[0]])
    key("Down")
    key("Escape")
    assert rows()==before
    print("PASS list row, both pages, exact numeric fields, +1 and -1, pitch selection, stale draft and cancel",flush=True)

    panel(lead)
    click(379,height-182)
    number(300,126)
    number(548,39)
    apply()
    assert rows()==[change(n,velocity=126-29*(n[0]//960)) if n in lead else n for n in before],rows()
    undo()
    chords=[n for n in before if n[0] in [0,3840]]
    panel(chords)
    click(498,height-182)
    number(250,24)
    shot("notes-strum")
    apply()
    assert rows()==sorted(change(n,tick=n[0]+24) if n in chords and n[1]>=60 else n for n in before),rows()
    undo()
    panel(chords)
    click(498,height-182)
    click(599,height-138)
    apply()
    assert rows()==sorted(change(n,tick=n[0]+30) if n in chords and n[1]<60 else n for n in before),rows()
    undo()
    panel(lead)
    click(610,height-182)
    number(290,75)
    number(590,95)
    shot("notes-condition")
    apply()
    expectation=[change(n,velocity=95) if n in lead and n[3]<75 else n for n in before]
    assert rows()==expectation,rows()
    undo()
    call("edit.redo")
    assert rows()==expectation
    print("PASS numeric ramp, two strum directions, conditional velocity on selection and redo",flush=True)
    click(width-17,14)
    assert app.wait(timeout=20)==0
    saved,=set(Path("exports").glob("dawlab-*/Studio/Studio.ardour"))-references
    Path("inspector.lua").write_text("""
        local clips=daw.music.snapshot({}).clips
        local count=0
        for _,c in ipairs(clips) do
            if c.source==clips[1].source then
                count=count+1
                local n=c.notes
                assert(#n==10 and n[1][4]==66 and n[4][4]==95 and n[5][4]==95)
                assert(n[6][4]==68 and n[9][4]==71 and n[10][4]==64)
                for _,note in ipairs(n) do assert(note[6]==64) end
            end
        end
        return count
    """)
    script=sp.Popen(launch[:3]+[str(saved.absolute()),"--live","--lua","/test/inspector.lua"],
                    stdout=sp.PIPE,text=True)
    children.append(script)
    assert select.select([script.stdout],[],[],15)[0]
    assert float(script.stdout.readline())==3
    time.sleep(.5)
    click(width-17,14)
    assert script.wait(timeout=20)==0
    print("PASS close and Lua reopen, all three linked clips, releases and unaffected notes",flush=True)
