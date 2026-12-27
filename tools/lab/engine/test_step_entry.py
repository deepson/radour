# SPDX-License-Identifier: GPL-3.0-or-later
"""STEP-01/02. Stopped MIDI step entry in a private Studio copy."""
import json
from pathlib import Path
import select
import subprocess as sp
import time


def exercise(call,invoke,key,control,view,wait_view,wait_for,children,click,width,app,launch,references,shot):
    assert Path.cwd()==Path("/test") and not Path("/dev/snd").exists()
    client=sp.Popen(["/trio"],stdin=sp.PIPE,stdout=sp.PIPE,text=True)
    children.append(client)

    def reply():
        assert select.select([client.stdout],[],[],5)[0]
        return client.stdout.readline().strip()

    def send(command):
        client.stdin.write(command)
        client.stdin.flush()

    def events():
        send("p")
        sent,*rows=json.loads(reply())
        assert sent==18,sent
        return rows

    assert reply()=="ready"
    original=call("music.snapshot")["clips"]
    c=original[0]
    cid=c["id"]
    assert c["start"]==0 and c["length"]==7680
    before=c["notes"]
    tid=c["track"]
    assert not [n for n in before if n[4]!=0]

    def linked():
        return [r for r in call("music.snapshot")["clips"] if r["source"]==c["source"]]

    def entered():
        return sorted(n for n in linked()[0]["notes"] if n[4]!=0)

    def insert(rows):
        return invoke("music.notes",clip=cid,mode="insert",before=[],after=rows)

    a=[100,82,60,55,3,44]
    b=[150,82,100,35,3,70]
    d=[220,82,40,35,3,66]
    rev=view()["revision"]
    for rows in ([],[a,b],[a,[7679,80,2,52,3,0]]):
        assert insert(rows)["isError"] and view()["revision"]==rev and entered()==[]
    assert not insert([a,d])["isError"] and entered()==[a,d]
    call("edit.undo")
    assert entered()==[]
    call("edit.redo")
    assert entered()==[a,d]
    call("edit.undo")
    assert call("music.snapshot")["clips"]==original
    print("PASS atomic insertion, conflict, boundaries and exact release velocities",flush=True)
    # Three distinct external senders. Notes on channel 7 must not
    # appear, nor may controllers or pressure advance the cursor.
    ports=sp.check_output(["jack_lsp"],text=True,timeout=5).splitlines()
    dest,=[p for p in ports if p.endswith(":Keys/midi_in 1")]
    out,=[p for p in ports if p.endswith(":Keys/midi_out 1")]
    for name in ("lead","pad","ignore"):
        sp.run(["jack_connect","Trio:"+name,dest],check=True,timeout=5)
    call("console.keyboard_link",route=tid,channel=0,enabled=True)
    call("console.midi_filter",route=tid,source="input",mode="filter",mask=14)
    call("transport.seek",frame=0)
    key("F8")
    wait_view(lambda v:v.get("piano",{}).get("clip")==cid)
    shot("step-off")
    settings=dict(clip=cid,tick=0,denominator=4,shape="straight",chord=False)

    def cur(v):
        return v["piano"].get("step_entry") or {}

    def cursor(tick,held=0):
        v=wait_view(lambda v:cur(v).get("tick")==tick and cur(v)["ready"]
                    and cur(v)["held"]==held and not cur(v)["pending"] and not v["busy"])
        settings["tick"]=tick
        assert not call("session.status")["playing"]
        return cur(v)

    def command(action="configure",**kw):
        settings.update(kw)
        call("workspace.step_entry",action=action,**settings)

    def note(n,v):
        call("workspace.key",note=n,velocity=v)

    def play(n,v,end):
        note(n,v)
        time.sleep(.14)
        note(n,0)
        cursor(end)

    def keyboard(on):
        call("workspace.keyboard",visible=on,octave=4,velocity=100,channel=4,transpose=0,span=7)

    click(1587,168)
    assert cursor(0)["length"]==1920
    shot("step-quarter")
    keyboard(True)
    time.sleep(.65)
    click(931,363) # actual white key in the floating keyboard
    cursor(1920)
    print("RESULT mouse key",entered(),flush=True)
    keyboard(False)
    time.sleep(.4)
    click(333,204)
    settings["denominator"]=8
    assert cursor(1920)["length"]==960
    keyboard(True)
    play(56,60,2880)
    keyboard(False)
    time.sleep(.4)
    click(723,204)
    cursor(3840)
    assert invoke("workspace.step_entry",action="tie",**settings)["isError"]
    click(528,204)
    settings["shape"]="dotted"
    assert cursor(3840)["length"]==1440
    keyboard(True)
    play(58,72,5280)
    keyboard(False)
    time.sleep(.4)
    click(377,204);click(596,204)
    settings.update(denominator=16,shape="triplet")
    assert cursor(5280)["length"]==320
    keyboard(True)
    for pos,pitch in enumerate((55,57,56),1):
        play(pitch,77,5280+320*pos)
    expected=[[0,60,1920,109,3,64],[1920,56,960,60,3,64],[3840,58,1440,72,3,64],
              [5280,55,320,77,3,64],[5600,57,320,77,3,64],[5920,56,320,77,3,64]]
    assert entered()==expected,entered()
    print("PASS virtual keyboard, rest, dot and exact triplet",flush=True)
    keyboard(False)
    time.sleep(.4)
    click(596,204);click(663,204)
    settings.update(shape="straight",chord=True)
    assert cursor(6240)["chord"]
    send("s")
    cursor(6240,2)
    assert entered()==expected
    cursor(6720)
    chord=[[6240,60,480,101,1,64],[6240,67,480,81,2,64]]
    assert entered()==expected+chord,entered()
    shot("step-chord")
    click(792,204)
    cursor(7200)
    tied=[n[:2]+[960]+n[3:] for n in chord]
    assert entered()==expected+tied
    click(864,204)
    cursor(7680)
    assert invoke("workspace.step_entry",action="rest",**settings)["isError"]
    assert invoke("workspace.step_entry",action="stop",**dict(settings,tick=0))["isError"]
    assert cursor(7680)["tick"]==7680
    # The first ruler cell seeks the step cursor, not the transport.
    click(289,237)
    cursor(0)
    command(chord=False)
    keyboard(True)
    rev=view()["revision"]
    note(expected[0][1],79)
    time.sleep(.22)
    note(expected[0][1],0)
    wait_view(lambda v: "ерекрытие" in v["notice"] and not v["busy"])
    assert cursor(0)["tick"]==0 and view()["revision"]==rev
    assert entered()==expected+tied
    command("stop")
    keyboard(False)
    assert not cur(view())
    call("edit.undo")
    assert entered()==expected+chord
    call("edit.undo")
    assert entered()==expected
    call("edit.redo")
    call("edit.redo")
    expected+=tied
    assert len(linked())==3 and all(sorted(n for n in r["notes"] if n[4]!=0)==expected for r in linked())
    print("PASS filtered external JACK chord, final release, tie, bar, stale position and two undo steps",flush=True)
    for name in ("lead","pad","ignore"):
        sp.run(["jack_disconnect","Trio:"+name,dest],check=True,timeout=5)
    sp.run(["jack_connect",out,"Trio:monitor"],timeout=5,check=True)
    start=len(events())
    call("transport.play",playing=True)
    wait_for(playing=True)
    time.sleep(2.3)
    call("transport.play",playing=False)
    wait_for(playing=False)

    def notes(start):
        time.sleep(.2)
        return [r for r in events()[start:] if r[1]&240==144 and r[3]>0]

    def verify(rows,_):
        wire=sorted([[t-rows[0][0],status,k,v] for t,status,k,v in rows if status!=144])
        desired=sorted([[tick*25//2,144+ch,k,v] for tick,k,_,v,ch,_ in expected])
        assert wire==desired,(wire,desired)
        print("PASS step attacks on JACK at exact positions",flush=True)

    verify(notes(start),False)
    sp.run(["jack_disconnect",out,"Trio:monitor"],timeout=5,check=True)
    click(width-17,14)
    assert app.wait(timeout=20)==0
    saved,=set(Path("exports").glob("dawlab-*/Studio/Studio.ardour"))-references
    Path("step.lua").write_text("""
        local n=0
        for _,c in ipairs(daw.music.snapshot({}).clips) do
            for _,r in ipairs(c.notes) do
                if r[5]>0 then n=n+1 end
            end
        end
        return n
    """)
    script=sp.Popen(launch[:3]+[str(saved.absolute()),"--live","--lua","/test/step.lua"],stdout=sp.PIPE,text=True)
    children.append(script)
    assert select.select([script.stdout],[],[],15)[0]
    assert float(script.stdout.readline())==3*len(expected)
    time.sleep(.45)
    click(width-17,14)
    assert script.wait(timeout=20)==0
    if Path("/gtk").is_dir():
        from runpy import run_path
        run_path("/midi_ensemble.py")["gtk_replay"](saved,children,key,control,click,shot,
            events,notes,verify,track="Keys",duration=2.3)
    assert client.communicate("q",timeout=8) and client.returncode==0
    print("PASS stopped step entry, MIDI wire, saved linked notes and Lua reopen",flush=True)
