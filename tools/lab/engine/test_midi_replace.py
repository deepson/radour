# SPDX-License-Identifier: GPL-3.0-or-later
"""MIDI-03. Record and replay overlapping MIDI layers and replacement in a private copy."""
from pathlib import Path
import json
import select
import shutil
import tempfile
import xml.etree.ElementTree as ET
import subprocess as sp
import time


def check_history(saved):
    # Decode both orders in a fresh host. Also reject an unknown or duplicate
    # ID on load and any external change, even if it matches the native order.
    for case in ("add","reverse","duplicate","unknown","id","type","transactions","reordered"):
        with tempfile.TemporaryDirectory(dir="/test") as temp:
            path=Path(temp)/saved.parent.name
            shutil.copytree(saved.parent,path)
            history=path/saved.with_suffix(".history").name
            before=history.read_bytes()

            def change():
                tree=ET.parse(history)
                root=tree.getroot()
                lists=root.findall("./UndoTransaction/StatefulDiffCommand[@type-name='ARDOUR::MidiPlaylist']/Changes/Regions")
                assert len(lists)==len(root)==3 and [[c.tag for c in r] for r in lists]==[
                    ["Add","Add"],["Add","Add"],["Add","Remove"]]
                if case=="duplicate":
                    lists[0][1].set("id",lists[0][0].get("id"))
                elif case=="unknown":
                    lists[0][1].set("id","777777777")
                elif case=="id":
                    lists[0][1].set("id",lists[1][1].get("id"))
                elif case=="type":
                    lists[0][1].tag="Remove"
                elif case=="transactions":
                    root[:]=list(reversed(list(root)))
                else:
                    for rows in lists[:2]:
                        rows[:]=sorted(rows,key=lambda r:int(r.get("id")),reverse=case=="reverse")
                    if case=="reordered":
                        rows=lists[0]
                        rows[:]=list(reversed(list(rows)))
                tree.write(history)

            external=case in ("id","type","transactions","reordered")
            if not external: change()
            with sp.Popen(["/app/host/dawlab-engine",path/saved.name,"--verify"],
                          env={},stdin=sp.PIPE,stdout=sp.PIPE) as p:
                token=""
                def call(seq,op,revision=0):
                    p.stdin.write(json.dumps([1,seq,token,revision,op]).encode()+b"\n")
                    p.stdin.flush()
                    assert select.select([p.stdout],[],[],12)[0],case
                    return json.loads(p.stdout.readline())
                token=call(0,"hello")["version"]["instance"]
                opened=call(1,"session.open_offline")
                assert not opened.get("error"),(case,opened)
                if external:
                    assert history.read_bytes()==before
                    change()
                staged=history.read_bytes()
                state=(path/saved.name).read_bytes()
                result=call(2,"session.save")
                if case in ("add","reverse"):
                    assert not result.get("error"),(case,result)
                else:
                    assert result.get("error")=="unsupported_history",(case,result)
                    assert history.read_bytes()==staged and (path/saved.name).read_bytes()==state
                call(3,"session.close",result["version"]["revision"])
                assert p.wait(timeout=12)==0
    print("PASS reloaded MIDI Add sets and rejected unknown/duplicate IDs, external ID, operation and order edits",flush=True)


def exercise(call,invoke,key,control,wait_view,wait_for,children,click,width,app,launch,references,shot,
             view,focus,play,save,set_note,instrument,clips,tid,before,original):
    assert Path.cwd()==Path("/test") and not Path("/dev/snd").exists()
    focus(1020,144)
    target=[c for c in before if c["track"]==tid]
    assert len(target)==3 and len({c["source"] for c in target})==1
    source=target[0]["source"]
    # One-tick probes at both cut boundaries and at the very last tick.
    # A note inside the punch must be removed, every outside note remains.
    for i,tick in enumerate([1918,1919,1920,5759,5760,7679]):
        call("music.add",clip=target[0]["id"],key=90+i,tick=tick,length=1,channel=13,velocity=75)
    before=clips()
    target=[c for c in before if c["track"]==tid]
    assert all([n[1] for n in c["notes"] if n[4]==13]==list(range(90,96)) for c in target)

    def current():
        return call("music.snapshot")["record_mode"]

    def active():
        return next(p for p in instrument()["playlists"] if p["active"])

    def mode(value):
        call("transport.record_mode",mode=value)
        assert current()==value

    def summary(rows):
        return [(c["id"],c["source"],c["start"],c["offset"],c["length"],c["layer"],
                 c["opaque"],[(n[0],n[1]) for n in c["notes"][:6]]) for c in rows]

    def undo_redo(old,new):
        call("edit.undo")
        assert clips()==old,(summary(clips()),summary(old))
        call("edit.redo")
        assert clips()==new,(summary(clips()),summary(new))

    def punch(start,end,pitch):
        call("transport.set_punch",start=start,end=end)
        call("transport.punch",in_enabled=True,out_enabled=True)
        call("transport.seek",frame=start-24000)
        key("space",shift=True)
        wait_for(recording=True,capturing=False)
        wait_for(recording=True,capturing=True)
        assert invoke("transport.record_mode",mode="layered")["isError"]
        time.sleep(.14)
        set_note(pitch,98)
        time.sleep(.22)
        set_note(pitch,0)
        wait_for(recording=True,capturing=False)
        return save()

    main=active()["id"]
    mode("sound_on_sound")
    start=120000
    call("transport.set_loop",start=start,end=start+72000)
    wait_view(lambda v: not v["busy"])
    key("r",alt=True,shift=True)
    assert wait_for(recording=True,playing=True)["analysis"]["loop_play"]
    for lap in [1,2]:
        until=time.monotonic()+3
        while time.monotonic()<until:
            now=call("session.status")
            if now["analysis"]["pass"]>=lap and now["frame"]>=start+8500:break
            time.sleep(.045)
        assert now["analysis"]["pass"]==lap and now["frame"]<start+48000,now
        set_note(60+lap,98)
        time.sleep(.19)
        set_note(60+lap,0)
    time.sleep(.18)
    mixed=save()
    layers=sorted([c for c in mixed if c not in before],key=lambda c:c["offset"])
    print("RESULT mixed",summary(mixed),flush=True)
    assert len(layers)==2 and all(c["frame"]==start and not c["opaque"] for c in layers)
    assert [[n[1] for n in c["notes"]] for c in layers]==[[60],[61]]
    undo_redo(before,mixed)
    print("PASS two transparent MIDI laps and undo/redo",flush=True)

    click(301,94)
    shot("replace-menu")
    click(382,211)
    time.sleep(.45)
    assert current()=="replace",current()
    call("edit.undo")
    assert current()=="sound_on_sound"
    call("edit.redo")
    assert current()=="replace"
    # An aborted pass and an empty pass must preserve the prior
    # regions and leave no command in front of the recording mode.
    call("transport.seek",frame=24000)
    play()
    set_note(75,98)
    time.sleep(.24)
    set_note(75,0)
    control(True);key("space");control(False)
    wait_for(recording=False,playing=False)
    wait_view(lambda v: v["midi_take"] is None and not v["busy"])
    assert clips()==mixed
    play()
    time.sleep(.28)
    assert save()==mixed
    call("edit.undo")
    assert current()=="sound_on_sound"
    call("edit.redo")
    assert current()=="replace"
    call("music.flag",clip=target[0]["id"],flag="position_locked",enabled=True)
    locked=clips()
    rev=call("session.status")["revision"]
    key("space",shift=True)
    time.sleep(.4)
    state=call("session.status")
    assert not state["recording"] and state["revision"]==rev and clips()==locked
    print("RESULT protected replace",view()["notice"],flush=True)
    call("edit.undo")
    assert clips()==mixed
    print("PASS interactive replacement, abort, empty pass, protected clip and history",flush=True)
    first=punch(24000,72000,75)
    print("RESULT first replace",summary(first),view()["notice"],flush=True)
    assert "Записано MIDI" in view()["notice"]
    take,=[c for c in first if c["source"] not in {old["source"] for old in mixed}]
    assert take["frame"]==24000 and take["length"]==3840 and take["opaque"]
    assert [(n[1],n[3],n[4]) for n in take["notes"]]==[(74,98,2)]
    pieces=[c for c in first if c["source"]==source and c["start"]<7680]
    assert len(pieces)==2 and pieces[0]["id"]==target[0]["id"]
    assert pieces[0]["start"]==0 and pieces[1]["start"]==pieces[1]["offset"]==5760
    heard=[n[1] for c in pieces for n in c["notes"] if n[4]==13]
    print("RESULT boundary probes",heard,[(p["offset"],p["length"]) for p in pieces],flush=True)
    assert heard==[90,91,94,95],heard
    assert [c["length"] for c in pieces]==[1920,1920]
    assert all(c in first for c in target[1:]+layers)
    assert call("session.regions")["value"]==original
    undo_redo(mixed,first)
    undo_redo(mixed,first)
    print("PASS native partition and exact restoration of linked source, fragments and layer order",flush=True)

    # Cover the second occurrence completely. It must disappear only
    # from this playlist, without changing its linked neighbours.
    second=punch(276000,396000,80)
    print("RESULT full replace",summary(second),view()["notice"],flush=True)
    assert target[1]["id"] not in [c["id"] for c in second] and target[2] in second
    assert all(c in second for c in pieces+layers)
    undo_redo(first,second)
    call("transport.punch",in_enabled=False,out_enabled=False)
    call("workspace.record_target",route="")
    call("console.playlist",route=tid,playlist=main,mode="new",name="Fresh MIDI")
    alternate=active()["id"]
    assert alternate!=main and not [c for c in clips() if c["track"]==tid]
    call("console.playlist",route=tid,playlist=main,mode="use",name="")
    assert clips()==second
    call("edit.undo")
    assert active()["id"]==alternate
    call("edit.redo")
    assert clips()==second and active()["id"]==main
    assert call("session.regions")["value"]==original
    print("PASS fully replaced clip, neighbours, playlist switch and history",flush=True)

    client=sp.Popen(["/trio"],stdin=sp.PIPE,stdout=sp.PIPE,text=True)
    children.append(client)
    def reply():
        assert select.select([client.stdout],[],[],5)[0]
        return client.stdout.readline().strip()
    assert reply()=="ready"

    def events():
        client.stdin.write("p")
        client.stdin.flush()
        sent,*rows=json.loads(reply())
        assert not sent
        return rows

    duration=8.55  # includes the completely covered second occurrence

    def notes(start):
        time.sleep(.2)
        return [r for r in events()[start:] if r[1]&240==144 and r[3]>0]

    def normalized(rows):
        return [[r[0]-rows[0][0],*r[1:]] for r in rows]

    out,=[p for p in sp.check_output(["jack_lsp"],text=True,timeout=5).splitlines() if p.endswith(":Keys/midi_out 1")]
    sp.run(["jack_connect",out,"Trio:monitor"],timeout=5,check=True)
    call("transport.seek",frame=0)
    call("transport.play",playing=True)
    wait_for(playing=True)
    time.sleep(duration)
    call("transport.play",playing=False)
    wait_for(playing=False)
    wire=normalized(notes(0))
    print("RESULT replacement JACK",wire[:20],flush=True)
    assert [r[2] for r in wire if r[1]==146].count(74)==1 and sorted(r[2] for r in wire if r[1]==146)==[60,61,74,79],wire
    assert [r[2] for r in wire if r[1]==157]==[90,91,94,95],wire
    sp.run(["jack_disconnect",out,"Trio:monitor"],timeout=5,check=True)
    click(width-17,14)
    assert app.wait(timeout=20)==0
    saved,=set(Path("exports").glob("dawlab-*/Studio/Studio.ardour"))-references
    check_history(saved)
    Path("replace.lua").write_text("""
        local m=daw.music.snapshot({})
        assert(m.record_mode=="replace" and #m.clips==%d)
        local found=0
        for _,c in ipairs(m.clips) do
            if c.source=="%s" then found=found+1 end
        end
        daw.transport.record_mode({mode="layered"})
        daw.edit.undo({})
        assert(daw.music.snapshot({}).record_mode=="replace")
        return found
    """ % (len(second),source))
    script=sp.Popen(launch[:3]+[str(saved.absolute()),"--live","--lua","/test/replace.lua"],stdout=sp.PIPE,text=True)
    children.append(script)
    assert select.select([script.stdout],[],[],15)[0]
    assert float(script.stdout.readline())==3
    time.sleep(.5)
    click(width-17,14)
    assert script.wait(timeout=20)==0
    if Path("/gtk").is_dir():
        from runpy import run_path
        def verify(rows,_):
            assert normalized(rows)==wire,(normalized(rows),wire)
        def history():
            def replay(command,count):
                for _ in range(count):
                    control(True);key(command);control(False)
                time.sleep(.5)
                key("Home")
                time.sleep(.5)
                start=len(events())
                key("space")
                time.sleep(duration)
                key("space")
                rows=normalized(notes(start))
                print("RESULT GTK",command,count,rows[:18],flush=True)
                return rows
            old=replay("z",3)
            assert all(r[1]!=146 for r in old) and [r[2] for r in old if r[1]==157]==list(range(90,96))*2,old
            both=replay("r",1)
            # Two independent passes may land at either relative offset.
            # Compare the real timing, channel, key and velocity to GPUI.
            laps=[r for r in wire if r[1]==146 and r[2] in (60,61)]
            assert [r for r in both if r[1]==146]==laps and [r for r in both if r[1]!=146]==old,both
            verify(replay("r",2),True)
            print("PASS GTK native undo, both transparent layers on redo, then identical replacement events",flush=True)
        run_path("/midi_ensemble.py")["gtk_replay"](
            saved,children,key,control,click,shot,events,notes,verify,track="Keys",duration=duration,test_history=history)
    assert client.communicate("q",timeout=8) and client.returncode==0
    print("PASS MIDI replacement, both loop layers on the wire and Lua reopen",flush=True)
