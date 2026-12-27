# SPDX-License-Identifier: GPL-3.0-or-later
"""STEP-03/04. Test independent pattern periods and rendered native notes."""
import json
from pathlib import Path
import select
import subprocess as sp
import time
import xml.etree.ElementTree as ET


def exercise(call,invoke,key,control,view,wait_view,wait_for,children,click,width,app,launch,references,shot):
    assert Path.cwd()==Path("/test") and not Path("/dev/snd").exists()

    def music():
        return call("music.snapshot")

    def banks():
        return music()["patterns"]

    assert banks()==[[]]*8
    original=music()["clips"]
    call("console.create",kind="midi",channels=1,count=1,name="Rows",master=True)
    tid=next(r["id"] for r in call("console.snapshot")["strips"] if r["name"]=="Rows")
    call("music.region",track=tid,start=0,end=576000)
    def clip():
        c,=[r for r in music()["clips"] if r["track"]==tid]
        return c
    cid=clip()["id"]
    assert clip()["length"]==46080 and not clip()["notes"]

    def row(pitch,channel,size,velocity,gate,accent):
        return [pitch,channel,size,120,velocity,gate,accent]+[0,75,0]*15

    drum=row(36,9,16,112,50,24)
    bass=row(24,0,15,68,80,7)
    bass[-3:]=[100,70,25] # retained but hidden outside the 15-step cycle
    intro=row(42,9,8,90,75,0)
    end=row(38,9,16,85,50,0)
    score=[[1,1920,1],[0,30720,1],[2,1920,2]]
    def store(index,rows):
        call("music.pattern_store",bank=index,before=banks()[index],after=rows)
        assert banks()[index]==rows

    store(0,[drum,bass])
    call("edit.undo")
    assert banks()==[[]]*8
    call("edit.redo")
    assert banks()[0]==[drum,bass]
    store(1,[intro])
    store(2,[end])
    dense=[[k,8,16,120]+16*[82,100,0] for k in range(10,18)]
    store(7,dense)
    saved=banks()
    rev=view()["revision"]
    for bad in ([36,9,0,120],[36,9,17,120],[36,16,16,120],[36,9,16,2400]):
        assert invoke("music.pattern_store",bank=0,before=saved[0],after=[bad+drum[4:]])["isError"]
    assert invoke("music.pattern_store",bank=0,before=[],after=[])["isError"]
    for parts in ([[7,1920,20]],[[0,59,1]],[[0,46080,2]],[[1,1920,1],[3,1920,1]],[[8,1920,1]]):
        assert invoke("music.sequence",clip=cid,tick=0,sections=parts)["isError"],parts
    assert view()["revision"]==rev and banks()==saved and not clip()["notes"]
    call("edit.undo")
    assert banks()[7]==[]
    print("PASS pattern bank history, malformed/stale settings and atomic placement limits",flush=True)
    key("F8")
    wait_view(lambda v: "piano" in v)
    if view()["piano"]["clip"]!=cid:
        click(98,232)
    wait_view(lambda v:v["piano"]["clip"]==cid)
    shot("sequence-off")
    click(1502,168)
    shot("sequence")
    seq=view()["piano"]["sequence"]
    assert seq and seq["bank"]==0 and seq["tick"]==0,seq
    def choose_bank(index):
        click(332+43*index,218)
        wait_view(lambda v:v["piano"]["sequence"]["bank"]==index)

    def done():
        wait_view(lambda v:not v["busy"])

    choose_bank(3)
    click(679,218)
    done()
    assert banks()[3]==[[36,9,16,480]+[0,75,0]*16]
    click(754,218)
    done()
    assert banks()[3]==[]
    choose_bank(0)
    # Enter a hit and change its velocity, gate and accent. Select
    # a different cell without altering it, then use native history.
    click(436,277)
    done()
    click(842,345)
    done()
    click(864,345)
    done()
    control(True,b"Shift_L")
    try:
        click(436,277)
    finally:
        control(False,b"Shift_L")
    done()
    click(389,308,3)
    assert view()["piano"]["sequence"]["row"]==1
    assert banks()[0][0][7:10]==[91,74,24],banks()[0][0][:11]
    click(582,345)
    done()
    assert banks()[0][1][2]==16 and banks()[0][1][-3:]==[100,70,25]
    shot("sequence-change")
    for _ in range(5):call("edit.undo")
    assert banks()[0]==[drum,bass]
    print("PASS GPUI bank creation, hidden cell, per-hit velocity, gate, accent, undo",flush=True)

    def section(index,steps,repeat=False):
        choose_bank(index)
        # One-row and two-row banks use different panel heights.
        y=441 if index==0 else 410
        for _ in range(abs(steps)):
            click(530 if steps>0 else 389,y)
        if repeat:click(701,y)
        click(750,y)
        actual=view()["piano"]["sequence"]["sections"]
        assert actual==score[:len(actual)] and actual[-1][0]==index,actual

    section(1,-2)       # 7680 -> 1920
    section(0,7)        # 1920 -> 30720 ticks
    section(2,-7,True)  # two independent copies
    shot("sequence-order")
    assert view()["piano"]["sequence"]["sections"]==score
    click(985,410)
    done()
    key("Escape")
    assert not view()["piano"]["sequence"]

    # Independent reference, no shared renderer or source traversal.
    expected=[[0,42,90,90,9,64],[960,42,90,90,9,64]]
    expected.extend([1920+step*120,36,60,127,9,64] for step in range(0,241,16))
    expected.extend([1920+step*120,24,96,75,0,64] for step in range(0,256,15))
    expected.extend([[32640,38,60,85,9,64],[34560,38,60,85,9,64]])
    expected.sort()
    saved=banks()
    assert sorted(clip()["notes"])==expected,clip()["notes"][:6]
    common={n[0] for n in expected if n[1]==24}&{n[0] for n in expected if n[1]==36}
    assert sorted(common)==[1920,30720]
    assert invoke("music.sequence",clip=cid,tick=0,sections=score)["isError"]
    call("edit.undo")
    assert not clip()["notes"] and banks()==saved
    call("edit.redo")
    assert sorted(clip()["notes"])==expected
    old=expected[-1]
    change=[*old[:3],99,*old[4:]]
    call("music.notes",clip=cid,mode="change",before=[old],after=[change])
    expected[-1]=change
    assert sorted(clip()["notes"])==expected and banks()==saved
    store(2,[])
    assert sorted(clip()["notes"])==expected
    call("edit.undo")
    assert banks()==saved
    assert all(c in music()["clips"] for c in original)
    print("PASS 15/16 phase at step 240, independent repeat, accents and gate lengths",flush=True)
    client=sp.Popen(["/trio"],stdin=sp.PIPE,stdout=sp.PIPE,text=True)
    children.append(client)

    def reply():
        assert select.select([client.stdout],[],[],5)[0]
        return client.stdout.readline().strip()

    def events():
        client.stdin.write("p")
        client.stdin.flush()
        sent,*rows=json.loads(reply())
        assert not sent
        return rows

    assert reply()=="ready"
    out,=[p for p in sp.check_output(["jack_lsp"],text=True,timeout=5).splitlines() if p.endswith(":Rows/midi_out 1")]
    sp.run(["jack_connect",out,"Trio:monitor"],timeout=5,check=True)
    start=len(events())
    call("transport.seek",frame=0)
    call("transport.play",playing=True)
    wait_for(playing=True)
    duration=9.6
    time.sleep(duration)
    call("transport.play",playing=False)
    wait_for(playing=False)

    def notes(start):
        time.sleep(.2)
        return [r for r in events()[start:] if r[1]&240 in (128,144)]

    def verify(rows,_):
        wire=sorted([[t-rows[0][0],status,k,v] for t,status,k,v in rows])
        desired=[]
        for t,k,length,v,ch,release in expected:
            desired.extend([[t*25//2,144+ch,k,v],[(t+length)*25//2,128+ch,k,release]])
        desired.sort()
        assert wire==desired,(len(wire),len(desired),[(a,b) for a,b in zip(wire,desired) if a!=b][:6])
        print("PASS JACK",len(wire),"attacks and releases at exact sample positions",flush=True)

    verify(notes(start),False)
    sp.run(["jack_disconnect",out,"Trio:monitor"],timeout=5,check=True)
    click(width-17,14)
    assert app.wait(timeout=20)==0
    path,=set(Path("exports").glob("dawlab-*/Studio/Studio.ardour"))-references
    def stored():
        node=ET.parse(path).find("Extra/RadourPatterns")
        assert node is not None and node.get("version")=="1"
        assert [json.loads(node.find(ch).get("rows")) for ch in "ABC"]==saved[:3]
    stored()
    Path("sequence.lua").write_text("""
        local m=daw.music.snapshot({})
        assert(#m.patterns==8 and m.patterns[1][2][3]==15 and m.patterns[1][2][50]==100)
        local before=m.patterns[3]
        local replace=m.patterns[2]
        daw.music.pattern_store({bank=2,before=before,after=replace})
        daw.edit.undo({})
        assert(daw.music.snapshot({}).patterns[3][1][1]==38)
        local clip="%s"
        local function count()
            for _,c in ipairs(daw.music.snapshot({}).clips) do
                if c.id==clip then return #c.notes end
            end
            error("missing sequencer clip")
        end
        local n=count()
        local function row(key, channel, cycle)
            local r={key,channel,cycle,120}
            for i=1,16 do
                table.insert(r,i==1 and 90 or 0)
                table.insert(r,75)
                table.insert(r,0)
            end
            return r
        end
        daw.music.pattern_store({bank=3,before={},after={row(36,9,16),row(24,0,15)}})
        daw.music.sequence({clip=clip,tick=36480,sections={{3,1920,1}}})
        assert(count()==n+3)
        daw.edit.undo({})
        daw.edit.undo({})
        assert(#daw.music.snapshot({}).patterns[4]==0)
        return count()
    """ % cid)
    script=sp.Popen(launch[:3]+[str(path.absolute()),"--live","--lua","/test/sequence.lua"],stdout=sp.PIPE,text=True)
    children.append(script)
    assert select.select([script.stdout],[],[],15)[0]
    assert float(script.stdout.readline())==len(expected)
    time.sleep(.45)
    click(width-17,14)
    assert script.wait(timeout=20)==0
    if Path("/gtk").is_dir():
        from runpy import run_path
        run_path("/midi_ensemble.py")["gtk_replay"](path,children,key,control,click,shot,
            events,notes,verify,track="Rows",duration=duration)
        stored()
    assert client.communicate("q",timeout=8) and client.returncode==0
    print("PASS session bank settings, rendered MIDI, Lua and linked sources intact",flush=True)
