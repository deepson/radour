# SPDX-License-Identifier: GPL-3.0-or-later
"""MIDI-04. Observe chase, Stop and Panic on a real private JACK port."""
from pathlib import Path
import json
import select
import subprocess as sp
import time


def exercise(call,invoke,key,wait_view,wait_for,children,click,width,app,launch,references):
    assert Path.cwd()==Path("/test") and not Path("/dev/snd").exists()
    client=sp.Popen(["/trio"],stdin=sp.PIPE,stdout=sp.PIPE,text=True)
    children.append(client)
    assert select.select([client.stdout],[],[],5)[0]
    assert client.stdout.readline().strip()=="ready"
    seen=0

    def read(label):
        nonlocal seen
        time.sleep(.28)
        client.stdin.write("p")
        client.stdin.flush()
        assert select.select([client.stdout],[],[],5)[0]
        sent,*rows=json.loads(client.stdout.readline())
        assert not sent
        messages=[tuple(e[1:]) for e in rows[seen:] if e[1]<240]
        seen=len(rows)
        print("RESULT chase",label,len(messages),[e for e in messages if e[0]&15==12][:8],flush=True)
        return messages

    def toggle(on,name="Keys"):
        banks=dict(enabled=True,sources="tracks",targets="apps",row=0,column=0)
        grid=call("workspace.midi_connections",**banks)["connections"]
        banks["row"]=grid["sources_list"].index(name+"  ·  1")
        banks["column"]=grid["targets_list"].index("Trio:monitor")
        selected=call("workspace.midi_connections",**banks)["connections"]
        assert selected["connected"]!=on
        key("Return")
        wait_view(lambda v: v["connections"] and v["connections"]["connected"]==on)
        key("Escape")

    def strip():
        return next(t for t in call("console.snapshot")["strips"] if t["name"]=="Keys")

    call("console.create",kind="midi",channels=1,count=1,name="Piano",master=True)
    key("m",alt=True,shift=True)
    key("F5")
    time.sleep(.6)
    toggle(True)
    tid=strip()["id"]
    clip=call("music.snapshot")["clips"][0]
    assert clip["track"]==tid and clip["length"]>=7480
    cid=clip["id"]
    call("music.add",clip=cid,tick=720,channel=12,key=68,length=6320,velocity=107)
    for tick,cc,value in [(480,64,127),(560,74,114),(7240,64,0)]:
        call("music.cc",clip=cid,tick=tick,channel=12,controller=cc,value=value)
    call("music.expression",clip=cid,tick=630,channel=12,kind="pitch",key=-1,value=9001)
    call("console.midi_filter",route=tid,source="playback",mode="filter",mask=1<<12)
    saved_clip=call("music.snapshot")["clips"][0]
    assert strip()["midi_chase"]==dict(enabled=True,available=True)

    def set_chase(on):
        call("console.midi_chase",route=tid,enabled=on)
        assert strip()["midi_chase"]==dict(enabled=on,available=True)

    def revision():
        return call("workspace.status")["revision"]

    def play(on):
        call("transport.play",playing=on)
        wait_for(playing=on)

    # Stop and locate can resolve twice, in the track and its output port.
    # Require the releases, not a particular interleaving of reset CCs.
    attack=(156,68,107)
    release=(140,68,107)
    resets=[(176+c,cc,0) for c in range(16) for cc in (64,123)]
    panic=resets+[(176+c,121,0) for c in range(16)]

    def stopped(label):
        play(False)
        messages=read(label)
        assert set(resets).issubset(messages),messages
        assert attack not in messages
        return messages

    call("transport.seek",frame=0)
    read("setup")
    play(True)
    assert read("lead")==[(188,64,127),(188,74,114),(236,41,70),attack]
    rev=revision()
    assert invoke("console.midi_chase",route=tid,enabled=False)["isError"]
    assert revision()==rev
    call("transport.seek",frame=24000)
    wait_for(playing=True)
    locate=read("locate")
    assert locate.count(attack)==1 and release in locate and locate.index(release)<locate.index(attack)
    assert set(resets).issubset(locate)
    call("transport.panic")
    wait_for(playing=True)
    assert sorted(read("panic"))==sorted(panic)
    assert release in stopped("stop")

    def resume(enabled):
        call("transport.seek",frame=27000)
        assert attack not in read("stopped-locate")
        play(True)
        assert read("chase" if enabled else "no-chase")==([attack] if enabled else [])
        assert (release in stopped("stop-resume"))==enabled

    resume(True)
    set_chase(False)
    rev=revision()
    set_chase(False)
    assert revision()==rev
    resume(False)
    call("edit.undo")
    assert strip()["midi_chase"]["enabled"]
    rev=revision()
    assert invoke("console.midi_chase",route=tid,enabled=1)["isError"]
    audio=next(t for t in call("console.snapshot")["strips"] if t["name"]=="Master")
    assert "midi_chase" not in audio
    assert invoke("console.midi_chase",route=audio["id"],enabled=True)["isError"]
    assert revision()==rev
    resume(True)
    call("edit.redo")
    resume(False)

    # Both tracks share one wire for this test. The on-screen panic key
    # must reach all 16 channels of both, independently of the filter.
    toggle(True,"Piano")
    read("second")
    click(11,65)
    assert sorted(read("ui-panic"))==sorted(panic*2)
    toggle(False,"Piano")
    toggle(False)
    read("unplug")
    call("transport.panic")
    assert read("off")==[]
    assert call("music.snapshot")["clips"][0]==saved_clip
    assert client.communicate("q",timeout=8) and client.returncode==0
    click(width-17,14)
    assert app.wait(timeout=20)==0
    saved,=set(Path("exports").glob("dawlab-*/Studio/Studio.ardour"))-references
    Path("chase.lua").write_text("""
        local tid="%s"
        local function track()
            for _,s in ipairs(daw.console.snapshot({}).strips) do
                if s.id==tid then return s end
            end
            error("missing track")
        end
        local strip=track()
        assert(strip.midi_chase.enabled==false and strip.midi_chase.available)
        assert(strip.midi_filter.playback.mask==4096)
        daw.console.midi_chase({route=tid,enabled=true})
        assert(track().midi_chase.enabled)
        daw.edit.undo({})
        assert(not track().midi_chase.enabled)
        daw.transport.panic({})
        return 48
    """ % tid)
    script=sp.Popen(launch[:3]+[str(saved.absolute()),"--live","--lua","/test/chase.lua"],
                    stdout=sp.PIPE,text=True)
    children.append(script)
    assert select.select([script.stdout],[],[],15)[0]
    assert float(script.stdout.readline())==48
    time.sleep(.5)
    click(width-17,14)
    assert script.wait(timeout=20)==0
    print("PASS native locate on/off, Stop, 16 channels on two tracks, Panic, Undo/Redo and Lua reopen",flush=True)
