# SPDX-License-Identifier: GPL-3.0-or-later
"""MIDI-06. Installed MIDNAM, named programs and precise JACK and SMF data."""
from pathlib import Path
import json
import select
import subprocess as sp
import time


def exercise(call,invoke,view,wait_for,completed,smf,key,click,control,shot,
             app,children,launch,references,width,height):
    assert Path.cwd()==Path("/test") and not Path("/dev/snd").exists()

    def revision():
        return call("session.status")["revision"]

    query=dict(model="",mode="",channel=0,bank=-1,program=-1)

    def names(**args):
        return call("music.midnam",**(query|args))

    before=revision()
    models=names()["models"]
    print("RESULT models",len(models),models[:3],flush=True)
    assert ["Roland","SC-88 Pro"] in models and ["MMA","Generic"] in models
    assert len(models)>400 and len({name for _,name in models})==len(models)
    assert not any(name=="?" for _,name in models)
    assert ["Roland","Fantom"] in models and ["Roland","JD-990"] in models
    loaded=0
    failed=[]
    for maker,model in models:
        try:
            page=names(model=model)
        except AssertionError as issue:
            failed.append((model,str(issue)[:132]))
            if len(failed)>6:break
            continue
        assert page["model"]==model and page["maker"]==maker and page["mode"] in page["modes"]
        assert all(0<=b<=16383 and 0<=p<=127 for b,p,_,_ in page["patches"])
        assert all(0<=n<=127 for kind in ("notes","controls","programs") for n,_ in page[kind])
        loaded+=1
    print("RESULT checked names",loaded,failed[:5],flush=True)
    assert not failed,failed
    gm=names(model="Generic",channel=0)
    drums=names(model="Generic",mode="General MIDI",channel=9)
    assert gm["set"]=="General MIDI Voices" and gm["mode"]=="General MIDI"
    assert drums["set"]=="General MIDI Drums" and not gm["notes"]
    assert dict(drums["notes"])[36]=="Bass Drum 1" and dict(drums["notes"])[38]=="Snare Drum 1"
    assert "Modulation" in dict(gm["controls"])[1] and "Brightness" in dict(gm["controls"])[74]
    assert dict(gm["programs"])[10]=="Music Box"
    sc=names(model="SC-88 Pro",channel=2,bank=131,program=8)
    print("RESULT Roland",sc["mode"],sc["banks"][:6],sc["programs"][:7],flush=True)
    assert sc["mode"]=="Default" and 131 in dict(sc["banks"])
    assert dict(sc["programs"])[8]=="Pop Celesta"
    for bad in [dict(model="../MIDI.midnam"),dict(model="Generic",mode="Missing"),dict(program=128),
                dict(channel=16),dict(bank=-2),dict(model="Generic",path="file")]:
        assert invoke("music.midnam",**(query|bad))["isError"]
    assert revision()==before
    print("PASS model, mode, per-channel drum and CC names, patch-specific bank commands, strict query",flush=True)

    original=call("music.snapshot")["clips"][0]
    cid=original["id"]

    def current():
        return next(c for c in call("music.snapshot")["clips"] if c["id"]==cid).get("programs",[])

    assert original["start"]==0 and not current()
    assert [131,8,"Pop Celesta","Chromatic Percussion"] in sc["patches"]
    key("F8")
    time.sleep(.6)
    click(230,height-144)
    def number(y,value):
        click(437,height-y)
        for digit in str(value):
            key(digit)

    def names_tab(tab,query=None):
        for _ in range(70):
            p=view()["piano"].get("midnam")
            if p is None and tab is None:return
            if p and p["tab"]==tab and not p["loading"] and (query is None or query==p["query"]):
                assert not p["error"],p
                return p
            time.sleep(.075)
        shot("midnam-failed-"+(tab or "back"))
        raise AssertionError((p,tab))

    def search(tab,text):
        for ch in text:
            key({" ":"space","-":"minus"}.get(ch,ch))
        names_tab(tab,text)

    number(242,3)
    number(214,720)
    shot("midnam-editor")
    click(493,height-319)
    names_tab("Модель")
    search("Модель","sc-88 pro")
    shot("midnam-model")
    key("Return")
    page=names_tab("Звук")
    assert page["model"]=="SC-88 Pro" and page["channel"]==2,page
    search("Звук","pop celesta")
    shot("midnam-patch")
    key("Return")
    names_tab(None)
    shot("midnam-draft")
    assert revision()==before and not current()
    key("Return")
    wait_for(revision=before+1)
    target=[[720,1,3,8,2]]
    assert current()==target,current()
    call("edit.undo")
    assert not current()
    call("edit.redo")
    assert current()==target
    call("music.program",clip=cid,channel=2,tick=2640,bank_msb=8,bank_lsb=3,program=0)
    target.append([2640,8,3,0,2])
    assert current()==target
    rev=revision()
    def clip():
        return next(c for c in call("music.snapshot")["clips"] if c["id"]==cid)
    def synced():
        for _ in range(50):
            s=view()
            if s["revision"]==revision() and not s["busy"]:
                time.sleep(.2)
                return
            time.sleep(.08)
        raise AssertionError("revision")
    synced()
    click(230,height-144)
    number(326,10)
    number(298,960)
    click(493,height-403)
    assert names_tab("Звук")["channel"]==9
    click(251,height-425)
    names_tab("Модель")
    search("Модель","mma")
    key("Return")
    page=names_tab("Звук")
    assert page["model"]=="Generic" and page["channel"]==9,page
    click(695,height-425)
    names_tab("Ноты")
    search("Ноты","snare drum 1")
    shot("midnam-drums")
    key("Return")
    names_tab(None)
    key("9")
    key("3")
    key("Return")
    wait_for(revision=rev+1)
    assert [960,"poly",93,9,38] in clip()["expression"],clip()["expression"]
    call("edit.undo")
    assert not clip().get("expression") and current()==target
    synced()
    rev=revision()
    click(230,height-144)
    number(270,1200)
    click(493,height-375)
    names_tab("Ноты")
    click(607,height-425)
    names_tab("CC")
    search("CC","brightness")
    shot("midnam-control")
    key("Return")
    names_tab(None)
    key("7")
    key("6")
    key("Return")
    wait_for(revision=rev+1)
    assert [1200,74,76,9] in clip()["cc"],clip()["cc"][:5]
    call("edit.undo")
    assert clip()["cc"]==original["cc"] and current()==target
    synced()
    click(230,height-144)
    click(493,height-375)
    names_tab("CC")
    search("CC","brightness")
    call("music.program",clip=cid,channel=2,tick=720,bank_msb=7,bank_lsb=13,program=80)
    synced()
    rev=revision()
    key("Return")
    names_tab(None)
    assert current()[0]==[720,7,13,80,2] and revision()==rev
    call("edit.undo")
    assert current()==target
    print("PASS GPUI named programs, percussion, CC, draft conflicts and undo",flush=True)

    client=sp.Popen(["/trio"],stdin=sp.PIPE,stdout=sp.PIPE,text=True)
    children.append(client)

    def reply():
        assert select.select([client.stdout],[],[],5)[0]
        return client.stdout.readline().strip()

    assert reply()=="ready"
    ports=sp.check_output(["jack_lsp"],text=True,timeout=5).splitlines()
    out,=[p for p in ports if p.endswith(":Keys/midi_out 1")]
    sp.run(["jack_connect",out,"Trio:monitor"],timeout=5,check=True)
    call("transport.seek",frame=0)
    call("transport.play",playing=True)
    wait_for(playing=True)
    assert invoke("music.midnam",**query)["isError"]
    time.sleep(1.0)
    call("transport.play",playing=False)
    wait_for(playing=False)
    time.sleep(.25)
    client.stdin.write("p")
    client.stdin.flush()
    sent,*rows=json.loads(reply())
    assert not sent
    patch=[r for r in rows if r[1]==194 or (r[1]==178 and r[2] in (0,32))]
    print("RESULT named JACK patches",patch[:8],flush=True)
    messages=[[178,0,1],[178,32,3],[194,8,0],[178,0,8],[178,32,3],[194,0,0]]
    assert [r[1:] for r in patch]==messages,patch
    assert [r[0]-patch[0][0] for r in patch]==[0]*3+[24000]*3
    sp.run(["jack_disconnect",out,"Trio:monitor"],timeout=5,check=True)
    assert client.communicate("q",timeout=8) and client.returncode==0
    call("export.midi",start=0,end=192000,label="Named",routes=[original["track"]])
    smf_events=smf(completed())
    selected=[e for e in smf_events if e[1]==194 or (e[1]==178 and e[2] in (0,32))]
    assert selected==[(720 if i<3 else 2640,*r[:2 if r[0]==194 else 3]) for i,r in enumerate(messages)],selected
    click(width-17,14)
    assert app.wait(timeout=20)==0
    saved,=set(Path("exports").glob("dawlab-*/Studio/Studio.ardour"))-references
    Path("names.lua").write_text("""
        local p=daw.music.midnam({model="SC-88 Pro",mode="Default",channel=2,bank=131,program=8})
        local found=false
        for _,patch in ipairs(p.programs) do
            if patch[1]==8 and patch[2]=="Pop Celesta" then found=true end
        end
        assert(found)
        local clips=daw.music.snapshot({}).clips
        local first=clips[1].programs[1]
        assert(first[1]==720 and first[2]==1 and first[3]==3 and first[4]==8 and first[5]==2)
        return p.bank
    """)
    script=sp.Popen(launch[:3]+[str(saved.absolute()),"--live","--lua","/test/names.lua"],stdout=sp.PIPE,text=True)
    children.append(script)
    assert select.select([script.stdout],[],[],15)[0]
    assert float(script.stdout.readline())==131
    time.sleep(.5)
    click(width-17,14)
    assert script.wait(timeout=20)==0
    print("PASS named bank and program via JACK, SMF, Undo/Redo and Lua reopen",flush=True)
