# SPDX-License-Identifier: GPL-3.0-or-later
"""MIDI-08. Marker scenes in GPUI, Lua and the private JACK Scene out port."""
from pathlib import Path
import json
import select
import subprocess as sp
import time
import xml.etree.ElementTree as ET


def exercise(call,invoke,key,wait_view,wait_for,children,click,width,app,launch,references,shot,control):
    assert Path.cwd()==Path("/test") and not Path("/dev/snd").exists()
    client=sp.Popen(["/trio"],stdin=sp.PIPE,stdout=sp.PIPE,text=True)
    children.append(client)
    assert select.select([client.stdout],[],[],5)[0]
    assert client.stdout.readline().strip()=="ready"
    seen=0

    def events():
        client.stdin.write("p")
        client.stdin.flush()
        assert select.select([client.stdout],[],[],5)[0]
        sent,*rows=json.loads(client.stdout.readline())
        assert not sent
        return rows

    def read(label):
        nonlocal seen
        time.sleep(.28)
        rows=events()
        wire=rows[seen:]
        seen=len(rows)
        print("RESULT scene",label,wire[:12],flush=True)
        return wire

    def mark(name):
        return next(m for m in call("music.snapshot")["markers"] if m["name"]==name)

    def patch_bytes(config):
        c,bank,program=config["channel"],config["bank"],config["program"]
        return ([[176+c,0,bank>>7],[176+c,32,bank&127]] if bank>=0 else [])+(
            [[192+c,program,0]] if program>=0 else [])

    def check(rows,*patches):
        packets=[r for r in rows if r[1]&240==192 or (r[1]&240==176 and r[2] in (0,32))]
        assert [r[1:] for r in packets]==sum((patch_bytes(p) for p in patches),[]),packets
        if len(patches)==2:
            assert [r[0]-packets[0][0] for r in packets]==[0]*3+[24000]*3,packets

    def at(value):
        return dict(start=value,end=value)

    def revision():
        return call("session.status")["revision"]

    def type_scene(value):
        # Wait for the owner and the child window to show the same
        # revision, otherwise the draft would intentionally reject it.
        rev=revision()
        wait_view(lambda v: v["revision"]==rev and not v["windows"]["locations"]["pending"])
        time.sleep(.2)
        click(1136,368)
        for k in value:
            key("space" if k==" " else k)

    def record(name,value):
        call("location.add",name=name,**at(value))
        return mark(name)["id"]

    first=record("Patch A",12000)
    second=record("Patch B",36000)
    a=dict(channel=12,bank=258,program=10)
    b=dict(channel=12,bank=16383,program=127)
    erase=dict(channel=0,bank=-1,program=-1)
    key("l",alt=True)
    wait_view(lambda v: v["windows"]["locations"]["visible"] and not v["windows"]["locations"]["pending"])
    shot("scene-markers")
    rev=revision()
    type_scene("13 259 11")
    key("Return")
    wait_for(revision=rev+1)
    shot("scene-first")
    assert mark("Patch A")["midi_scene"]==a
    call("edit.undo")
    assert "midi_scene" not in mark("Patch A")
    call("edit.redo")
    call("location.midi_scene",id=second,**b)
    assert mark("Patch B")["midi_scene"]==b
    rev=revision()
    call("location.midi_scene",id=first,**a)
    for invalid in [dict(channel=16),dict(bank=-2),dict(program=128),dict(bank=16384)]:
        assert invoke("location.midi_scene",id=first,**(a|invalid))["isError"]
    assert invoke("location.flag",id=first,flag="cd",enabled=True)["isError"]
    assert revision()==rev
    call("location.flag",id=first,flag="locked",enabled=True)
    assert invoke("location.midi_scene",id=first,**erase)["isError"]
    call("edit.undo")
    shot("scene-ready")
    type_scene("13 2 3")
    old=dict(channel=12,bank=-1,program=17)
    call("location.midi_scene",id=first,**old)
    rev=revision()
    assert mark("Patch A")["midi_scene"]==old
    shot("scene-stale")
    key("Return")
    shot("scene-conflict")
    print("RESULT conflict",rev,revision(),old,mark("Patch A")["midi_scene"],flush=True)
    assert revision()==rev and mark("Patch A")["midi_scene"]==old
    key("Escape")
    assert call("workspace.status")["windows"]["locations"]["visible"]
    call("edit.undo")
    assert mark("Patch A")["midi_scene"]==a
    rev=revision()
    type_scene("13 0 0")
    shot("scene-remove")
    key("Return")
    wait_for(revision=rev+1)
    assert "midi_scene" not in mark("Patch A")
    call("edit.undo")
    assert mark("Patch A")["midi_scene"]==a
    key("l",alt=True)
    call("location.remove",id=second)
    call("edit.undo")
    assert mark("Patch B")["midi_scene"]==b

    ports=sp.check_output(["jack_lsp"],text=True,timeout=5).splitlines()
    port,=[p for p in ports if p.endswith(":Scene out")]
    sp.run(["jack_connect",port,"Trio:monitor"],timeout=5,check=True)
    read("setup")
    call("transport.seek",frame=0)
    call("transport.play",playing=True)
    wait_for(playing=True)
    assert invoke("location.midi_scene",id=first,**erase)["isError"]
    time.sleep(1.05)
    call("transport.play",playing=False)
    wait_for(playing=False)
    play=read("play")
    check(play,a,b)
    for pos,want in [(18000,a),(43000,b),(18000,a)]:
        call("transport.seek",frame=pos)
        check(read(pos),want)
    call("location.move",id=second,**at(30000))
    call("transport.seek",frame=33000)
    check(read("moved"),b)
    call("edit.undo")
    call("transport.seek",frame=34000)
    check(read("undo"),a)
    print("RESULT scenes metadata",mark("Patch A"),mark("Patch B"),flush=True)
    sp.run(["jack_disconnect",port,"Trio:monitor"],timeout=5,check=True)
    # The internal port is an ordinary source in both the quick menu
    # and the MIDI matrix, without exposing device names to scripts.
    call("console.create",kind="midi",channels=1,count=1,name="Piano",master=True)

    def piano():
        return next(t for t in call("console.snapshot")["strips"] if t["name"]=="Piano")

    tid=piano()["id"]
    key("m",alt=True,shift=True)
    key("F5")
    time.sleep(.5)
    def toggle(output,on):
        banks=dict(enabled=True,sources="tracks" if output else "apps",targets="apps" if output else "tracks",row=0,column=0)
        grid=call("workspace.midi_connections",**banks)["connections"]
        track="Piano  ·  1"
        banks["row"]=grid["sources_list"].index(track if output else "Сцены MIDI · Scene out")
        banks["column"]=grid["targets_list"].index("Trio:monitor" if output else track)
        selected=call("workspace.midi_connections",**banks)["connections"]
        assert selected["connected"]!=on
        key("Return")
        wait_view(lambda v: v["connections"] and v["connections"]["connected"]==on)
        if not output: shot("scene-input")
        key("Escape")

    toggle(False,True)
    assert piano()["scene_inputs"]==[0] and piano()["monitor"]==0
    call("edit.undo")
    assert not piano().get("scene_inputs")
    call("edit.redo")
    assert piano()["scene_inputs"]==[0]
    call("console.scene_link",route=tid,channel=0,enabled=False)
    assert not piano().get("scene_inputs")
    rev=revision()
    assert invoke("console.scene_link",route=tid,channel=1,enabled=True)["isError"]
    assert revision()==rev
    call("edit.undo")
    toggle(True,True)
    call("console.monitor",route=tid,choice=1,scope="single",routes=[])
    call("transport.seek",frame=0)
    read("routed-setup")
    call("transport.play",playing=True)
    wait_for(playing=True)
    assert invoke("console.scene_link",route=tid,channel=0,enabled=False)["isError"]
    time.sleep(1.03)
    call("transport.play",playing=False)
    wait_for(playing=False)
    check(read("routed"),a,b)
    call("transport.seek",frame=18000)
    check(read("routed-locate"),a)
    # Both paths meet at one JACK input. The six bank/program messages
    # should now arrive twice, one copy from each connection.
    sp.run(["jack_connect",port,"Trio:monitor"],timeout=5,check=True)
    call("transport.seek",frame=0)
    read("parallel-setup")
    call("transport.play",playing=True)
    wait_for(playing=True)
    time.sleep(1.03)
    call("transport.play",playing=False)
    wait_for(playing=False)
    parallel=[r for r in read("parallel") if r[1]&240==192 or (r[1]&240==176 and r[2] in (0,32))]
    assert len(parallel)==12,parallel
    assert sorted([r[0]-parallel[0][0],*r[1:]] for r in parallel)==sorted(
        [[t,*msg] for t,p in [(0,a),(24000,b)] for msg in patch_bytes(p)]*2),parallel
    sp.run(["jack_disconnect",port,"Trio:monitor"],timeout=5,check=True)
    toggle(True,False)
    click(width-17,14)
    assert app.wait(timeout=20)==0
    saved,=set(Path("exports").glob("dawlab-*/Studio/Studio.ardour"))-references
    scenes=ET.parse(saved).findall(".//Location/SceneChange")
    print("RESULT saved scenes",[s.attrib for s in scenes],flush=True)
    assert len(scenes)==2 and len(play)==6
    Path("scene.lua").write_text("""
        local tid="%s"
        local id="%s"
        local function track()
            for _,s in ipairs(daw.console.snapshot({}).strips) do
                if s.id==tid then return s end
            end
        end
        local function scene()
            for _,m in ipairs(daw.music.snapshot({}).markers) do
                if m.id==id then return m.midi_scene end
            end
        end
        assert(track().scene_inputs[1]==0)
        assert(scene().bank==258 and scene().program==10 and scene().channel==12)
        daw.console.scene_link({route=tid,channel=0,enabled=false})
        assert(not track().scene_inputs)
        daw.edit.undo({})
        assert(track().scene_inputs[1]==0)
        daw.location.midi_scene({id=id,channel=0,program=1,bank=-1})
        assert(scene().bank==-1 and scene().program==1)
        daw.edit.undo({})
        assert(scene().bank==258)
        return 16
    """ % (tid,first))
    script=sp.Popen(launch[:3]+[str(saved.absolute()),"--live","--lua","/test/scene.lua"],stdout=sp.PIPE,text=True)
    children.append(script)
    assert select.select([script.stdout],[],[],15)[0]
    assert float(script.stdout.readline())==16
    time.sleep(.5)
    click(width-17,14)
    assert script.wait(timeout=20)==0
    if Path("/gtk").is_dir():
        from runpy import run_path
        run_path("/midi_ensemble.py")["gtk_replay"](
            saved,children,key,control,click,shot,events,lambda i:events()[i:],lambda data,_:check(data,a,b),
            restore_scene=True)
    assert client.communicate("q",timeout=8) and client.returncode==0
    print("PASS GPUI scenes, conflict, exact wire time, forward and reverse locate, move, internal MIDI link and Lua reopen",flush=True)
