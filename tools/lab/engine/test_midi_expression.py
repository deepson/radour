# SPDX-License-Identifier: GPL-3.0-or-later
"""MIDI-05, ROLL-05. Private JACK, native MIDI export, no external devices."""
from pathlib import Path
import select
import subprocess as sp
import time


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
        return c.get("expression",[]),c.get("programs",[]),c["cc"]

    def rev():
        return call("workspace.status")["revision"]

    def expr(kind,tick,value,channel=1,note=-1):
        call("music.expression",clip=cid,kind=kind,tick=tick,channel=channel,key=note,value=value)

    def program(ch,number,msb=2,lsb=3):
        call("music.program",clip=cid,channel=ch,tick=720,bank_msb=msb,bank_lsb=lsb,program=number)

    assert state()==([],[],original["cc"])
    program(1,4)
    program(15,4)
    pair=[[720,2,3,4,1],[720,2,3,4,15]]
    assert state()[1]==pair
    program(1,-1)
    assert state()[1]==pair[1:]
    call("edit.undo")
    assert state()[1]==pair
    call("edit.redo")
    assert state()[1]==pair[1:]
    call("edit.undo")
    program(15,127,127,126)
    assert state()[1]==[pair[0],[720,127,126,127,15]]
    call("edit.undo")
    assert state()[1]==pair
    before=rev()
    for bad in [dict(bank_msb=128),dict(program=-2),dict(channel=16),dict(tick=original["length"])]:
        params=dict(clip=cid,channel=1,tick=720,bank_msb=2,bank_lsb=3,program=4)
        assert invoke("music.program",**(params|bad))["isError"]
    for bad in [dict(kind="wrong"),dict(key=60),dict(kind="poly"),dict(kind="pressure",value=128),
                dict(channel=16),dict(value=16384),dict(tick=-1)]:
        params=dict(clip=cid,channel=1,tick=960,key=-1,kind="pitch",value=8192)
        assert invoke("music.expression",**(params|bad))["isError"]
    for cc in (0,32):
        assert invoke("music.cc",clip=cid,tick=720,channel=1,controller=cc,value=7)["isError"]
    assert rev()==before and state()[1]==pair
    call("edit.redo")
    assert state()[1]==[pair[0],[720,127,126,127,15]]
    print("PASS identical simultaneous patches isolated by channel, both bank bytes, protected history",flush=True)

    expr("pitch",960,8193)
    expr("pressure",1200,93)
    expr("poly",1440,97,note=60)
    expr("poly",1440,29,note=64)
    expr("pitch",960,16383,15)
    expr("pressure",1200,0,15)
    expr("poly",1440,7,15,60)
    expression=sorted([[960,"pitch",8193,1,-1],[1200,"pressure",93,1,-1],[1440,"poly",97,1,60],
                       [1440,"poly",29,1,64],[960,"pitch",16383,15,-1],[1200,"pressure",0,15,-1],
                       [1440,"poly",7,15,60]])
    assert state()[0]==expression,state()[0]
    expr("pitch",960,8192)
    assert [960,"pitch",8192,1,-1] in state()[0]
    expr("pitch",960,-1)
    assert len(state()[0])==len(expression)-1
    call("edit.undo")
    call("edit.undo")
    assert state()[0]==expression
    for cc,tick,value in [(1,1920,76),(64,2400,127),(64,3840,0),(74,2880,116)]:
        call("music.cc",clip=cid,channel=1,tick=tick,controller=cc,value=value)
    expected=state()
    before=rev()
    expr("pitch",960,8193)
    expr("pressure",1680,-1)
    program(1,4)
    assert rev()==before
    call("transport.play",playing=True)
    wait_for(playing=True)
    assert invoke("music.expression",clip=cid,tick=960,channel=1,key=-1,kind="pitch",value=200)["isError"]
    call("transport.play",playing=False)
    wait_for(playing=False)
    assert rev()==before and state()==expected and clip()["notes"]==original["notes"]
    print("PASS independent pitch, pressure and poly pressure per key and channel, no-op and rolling rejection",flush=True)

    key("F8")
    time.sleep(.5)
    shot("expression-roll")
    def number(y,value):
        click(437,height-y)
        for digit in str(value):
            key(digit)

    def lanes():
        return [(p["kind"],p["number"]) for p in view()["piano"]["lanes"]]

    assert lanes()==[("velocity",None)]
    click(230,height-144)
    shot("expression-editor")
    click(490,height-294)
    shot("expression-pitch")
    number(270,2)
    number(242,960)
    number(214,10001)
    shot("expression-draft")
    assert state()==expected
    key("Return")
    time.sleep(.4)
    shot("expression-write")
    assert [960,"pitch",10001,1,-1] in state()[0],(view()["piano"],state()[0])
    assert lanes()==[("pitch",None)]
    call("edit.undo")
    assert state()==expected
    click(480,height-119,3)
    assert [960,"pitch",8193,1,-1] not in state()[0],state()[0]
    call("edit.undo")
    assert state()==expected
    click(230,height-99)
    shot("expression-dual")
    assert lanes()==[("pitch",None),("cc",1)],lanes()
    click(687,height-121)
    changed=state()
    assert changed[:2]==expected[:2] and changed[2]!=expected[2]
    assert any(cc[0]==1920 and cc[1]==1 and cc[3]==1 and abs(cc[2]-64)<=3 for cc in changed[2]),changed[2]
    call("edit.undo")
    assert state()==expected
    click(230,height-144)
    shot("expression-cc")
    click(490,height-325)
    shot("expression-program")
    number(298,720)
    number(270,5)
    number(242,6)
    number(214,7)
    shot("expression-program-draft")
    key("Return")
    time.sleep(.4)
    assert state()[1]==[[720,5,6,7,1],[720,127,126,127,15]],state()[1]
    assert lanes()==[("pitch",None),("program",None)]
    call("edit.undo")
    assert state()==expected
    shot("expression-dual-program")
    print("PASS GPUI exact 14-bit entry, right-click erase, two lanes, CC and bank/program edit with Undo",flush=True)

    call("export.midi",start=0,end=192000,label="Expressions",routes=[original["track"]])
    events=smf(completed())
    selected=[e for e in events if (e[1]&15) in [1,15]]
    print("RESULT channel output",selected[:32],flush=True)
    for ch,msb,lsb,number in [(1,2,3,4),(15,127,126,127)]:
        actual=[e for e in selected if e[0]==720 and (e[1]&15)==ch]
        assert actual==[(720,176+ch,0,msb),(720,176+ch,32,lsb),(720,192+ch,number)],actual
    for message in [(960,225,1,64),(960,239,127,127),(1200,209,93),(1200,223,0),
                    (1440,161,60,97),(1440,161,64,29),(1440,175,60,7),
                    (1920,177,1,76),(2400,177,64,127),(3840,177,64,0),(2880,177,74,116)]:
        assert message in selected,message
    print("PASS real SMF output with bank MSB/LSB, program, CC1/64/74 and all expression bytes",flush=True)
    click(width-17,14)
    assert app.wait(timeout=20)==0
    saved,=set(Path("exports").glob("dawlab-*/Studio/Studio.ardour"))-references
    Path("expression.lua").write_text("""
        local function clip()
            for _,c in ipairs(daw.music.snapshot({}).clips) do
                if c.id=="%s" then return c end
            end
        end
        local c=clip()
        assert(#c.expression==7 and #c.programs==2)
        assert(c.programs[2][4]==127 and c.programs[2][5]==15)
        local a={clip=c.id,channel=1,tick=960,kind="pitch",key=-1,value=6400}
        daw.music.expression(a)
        assert(clip().expression[1][3]==6400)
        daw.edit.undo({})
        assert(clip().expression[1][3]==8193)
        daw.music.program({clip=c.id,channel=1,tick=720,bank_msb=0,bank_lsb=0,program=-1})
        assert(#clip().programs==1 and clip().programs[1][5]==15)
        daw.edit.undo({})
        assert(#clip().programs==2)
        return 37
    """ % cid)
    script=sp.Popen(launch[:3]+[str(saved.absolute()),"--live","--lua","/test/expression.lua"],
                    stdout=sp.PIPE,text=True)
    children.append(script)
    assert select.select([script.stdout],[],[],15)[0]
    assert float(script.stdout.readline())==37
    time.sleep(.5)
    click(width-17,14)
    assert script.wait(timeout=20)==0
    print("PASS immediate close, reopen in Lua, channel-preserving program and expression undo",flush=True)
