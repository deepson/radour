# SPDX-License-Identifier: GPL-3.0-or-later
"""MIDI-01/02. Multiple live inputs, native track filters and expression."""
from pathlib import Path
import json
import os
import select
import subprocess as sp
import time


def exercise(call,key,control,wait_view,wait_for,children,click,width,app,launch,references,shot):
    assert Path.cwd()==Path("/test") and not Path("/dev/snd").exists()
    client=sp.Popen(["/trio"],stdin=sp.PIPE,stdout=sp.PIPE,text=True)
    children.append(client)

    def reply():
        assert select.select([client.stdout],[],[],5)[0]
        return client.stdout.readline().strip()

    def events():
        client.stdin.write("p")
        client.stdin.flush()
        sent,*received=json.loads(reply())
        assert sent==18,sent
        return received

    assert reply()=="ready"
    call("console.create",kind="midi",channels=1,count=1,name="Piano",master=True)
    tid=next(t["id"] for t in call("console.snapshot")["strips"] if t["name"]=="Piano")
    key("m",alt=True,shift=True)
    key("F5")
    time.sleep(.5)

    def toggle(src,dst,on):
        output=dst.startswith("Trio:")
        banks=dict(enabled=True,sources="tracks" if output else "apps",targets="apps" if output else "tracks",row=0,column=0)
        grid=call("workspace.midi_connections",**banks)["connections"]
        banks["row"]=grid["sources_list"].index(src)
        banks["column"]=grid["targets_list"].index(dst)
        selected=call("workspace.midi_connections",**banks)["connections"]
        assert selected["connected"]!=on
        key("Return")
        wait_view(lambda v: v["connections"] and v["connections"]["connected"]==on)

    piano="Piano  ·  1"

    def record_wires(on):
        toggle("Keys  ·  1","Trio:start",on)
        for port in ("lead","pad","ignore"):
            toggle("Trio:"+port,piano,on)
        if on: shot("ensemble-inputs")
        key("Escape")

    def takes():
        return [c for c in call("music.snapshot")["clips"] if c["track"]==tid]

    record_wires(True)
    call("console.midi_filter",route=tid,source="input",mode="filter",mask=6)
    call("workspace.record_target",route=tid)
    call("transport.seek",frame=0)
    key("space",shift=True)
    wait_for(recording=True,playing=True)
    wait_view(lambda v:v["midi_take"]==tid)
    time.sleep(1.7)
    key("space")
    wait_for(recording=False,playing=False)
    wait_view(lambda v:v["midi_take"] is None and not v["busy"])
    call("workspace.record_target",route="")
    take,=takes()
    events()
    print("RESULT live inputs",take["notes"][:6],take["cc"][:6],take["expression"][:10],flush=True)
    t0=take["notes"][0][0]

    def compare(rows,expected):
        assert len(rows)==len(expected),rows[:16]
        for (tick,*args),(step,*want) in zip(rows,expected):
            assert abs(tick-t0-step*120)<=2 and args==want,(tick,t0,step,args,want)

    compare(take["notes"],[(0,60,1920,101,1,53),(1,67,1920,81,2,37)])
    compare(take["cc"],[(3,74,114,1),(4,74,31,2)])
    compare(take["expression"],[(6,"pitch",9001,1,-1),(7,"pitch",6300,2,-1),
                                (9,"pressure",45,1,-1),(10,"pressure",94,2,-1),
                                (12,"poly",73,1,60),(13,"poly",64,2,67)])
    call("edit.undo")
    assert not takes()
    call("edit.redo")
    assert takes()==[take]
    record_wires(False)
    toggle(piano,"Trio:monitor",True)
    key("Escape")

    def music_since(start):
        # Exclude transport Stop, sustain/panic and reset CCs. Preserve
        # channel pressure, NoteOff velocity and both bytes of the bend.
        return [(t,status,one,two) for t,status,one,two in events()[start:]
                if status<240 and (status&240!=176 or one==74)]

    def replay(mode):
        if mode!="all":
            call("console.midi_filter",route=tid,source="playback",mode=mode,mask=32768 if mode=="force" else 0)
        call("transport.seek",frame=0)
        start=len(events())
        call("transport.play",playing=True)
        wait_for(playing=True)
        time.sleep(1.35)
        call("transport.play",playing=False)
        wait_for(playing=False)
        data=music_since(start)
        print("RESULT playback",mode,data[:18],flush=True)
        assert takes()==[take]
        return data

    direct=replay("all")
    muted=replay("filter")
    call("edit.undo")
    forced=replay("force")

    def verify(data,remap):
        expected=[(0,145,60,101),(1,146,67,81),(3,177,74,114),(4,178,74,31),
                  (6,225,41,70),(7,226,28,49),(9,209,45,0),(10,210,94,0),
                  (12,161,60,73),(13,162,67,64),(16,129,60,53),(17,130,67,37)]
        assert len(data)==len(expected),len(data)
        for (frame,*msg),(step,status,a,b) in zip(data,expected):
            assert msg==[status|15 if remap else status,a,b],(step,msg)
            assert abs(frame-data[0][0]-step*1500)<=25,(frame,step)

    toggle(piano,"Trio:monitor",False)
    key("Escape")
    click(width-17,14)
    assert app.wait(timeout=20)==0
    saved,=set(Path("exports").glob("dawlab-*/Studio/Studio.ardour"))-references
    Path("ensemble.lua").write_text("""
        local tid="%s"
        for _,s in ipairs(daw.console.snapshot({}).strips) do
            if s.id==tid then
                local f=s.midi_filter
                assert(f.input.mode=="filter" and f.input.mask==6)
                assert(f.playback.mode=="force" and f.playback.mask==32768)
                for _,c in ipairs(daw.music.snapshot({}).clips) do
                    if c.track==tid then
                        assert(#c.notes==2 and #c.cc==2 and #c.expression==6)
                        assert(c.notes[1][6]==53 and c.notes[2][6]==37)
                        assert(c.expression[1][3]==9001 and c.expression[6][5]==67)
                        return 18
                    end
                end
            end
        end
        error("missing recorded track")
    """ % tid)
    script=sp.Popen(launch[:3]+[str(saved.absolute()),"--live","--lua","/test/ensemble.lua"],
                    stdout=sp.PIPE,text=True)
    children.append(script)
    assert select.select([script.stdout],[],[],15)[0]
    assert float(script.stdout.readline())==18
    time.sleep(.5)
    click(width-17,14)
    assert script.wait(timeout=20)==0
    verify(direct,False)
    verify(forced,True)
    assert not muted,muted[:16]
    if Path("/gtk/start.sh").is_file():
        gtk_replay(saved,children,key,control,click,shot,events,music_since,verify)
    assert client.communicate("q",timeout=8) and client.returncode==0
    print("PASS three JACK inputs, two recorded channels, expression, undo/redo, playback bytes and Lua reopen",flush=True)


def gtk_replay(saved,children,key,control,click,shot,events,music_since,verify,destination="Trio:monitor",test_input=None,restore_scene=False,track="Piano",duration=1.45,test_history=None):
    # Separate local GTK profile, same virtual server and unmodified session.
    home=Path("/test/gtk-home")
    config=home/".config/dawlab9"
    config.mkdir(parents=True)
    (config/".a9").touch()
    (config/".nevernag").touch()
    (config/"instant.xml").write_text('<instant><no-memory-warning/><Main x="0" y="0" w="1920" h="1080" current-tab="editor"/></instant>')
    (config/"config").write_text("""<Ardour><Config/><Extra><AudioMIDISetup><EngineStates>
<State backend="JACK" driver="" device="" input-device="" output-device="" sample-rate="48000"
buffer-size="1024" n-periods="0" input-latency="0" output-latency="0" lm-input="" lm-output=""
active="1" use-buffered-io="0" midi-option="" lru="1"><MIDIDevices/></State>
</EngineStates></AudioMIDISetup></Extra></Ardour>""")
    env=dict(os.environ,HOME=str(home),GDK_BACKEND="x11",ARDOUR_BACKEND_PATH="/gtk/lib/ardour9/backends",
             LV2_PATH="/gtk/lib/ardour9/LV2")
    # -P suppresses even saved internal links. Restore only in the
    # dedicated scene test on the isolated private JACK server.
    opts=[] if restore_scene else ["-P"]
    gtk=sp.Popen(["/gtk/start.sh","-a","-n",*opts,"-c","isolated-frontend",saved.absolute()],env=env)
    children.append(gtk)
    for _ in range(55):
        time.sleep(.25)
        assert gtk.poll() is None
        ports=sp.check_output(["jack_lsp"],text=True,timeout=5).splitlines()
        port=next((p for p in ports if p.endswith(f":{track}/midi_out 1")),None)
        if port: break
    time.sleep(2)
    shot("ensemble-gtk")
    assert port,ports[:10]
    assert "/gtk/lib/ardour9/libardour.so" in Path(f"/proc/{gtk.pid}/maps").read_text()
    if restore_scene:
        connections=sp.check_output(["jack_lsp","-c"],text=True,timeout=5).splitlines()
        source,=[p for p in connections if p.endswith(":Scene out") and not p[0].isspace()]
        target=port.split(":")[0]+":Piano/midi_in 1"
        i=connections.index(source)
        print("RESULT restored scene source",connections[i:i+2],flush=True)
        assert connections[i+1].strip()==target,connections[i:i+3]
    sp.run(["jack_connect",port,destination],timeout=5,check=True)
    # Xvfb has no window manager. The last GPUI close left the pointer
    # outside the smaller GTK window. Return it to the blank toolbar.
    click(690,18)
    key("Home")
    time.sleep(.6)
    start=len(events())
    key("space")
    time.sleep(duration)
    key("space")
    data=music_since(start)
    print("RESULT GTK playback",[row[:4] for row in data[:18]],flush=True)
    verify(data,True)
    if test_history:
        test_history()
    if test_input:
        test_input(next(p for p in ports if p.endswith(":Piano/midi_in 1")))
    sp.run(["jack_disconnect",port,destination],timeout=5,check=True)
    for command in ("s","q"):
        control(True)
        key(command)
        control(False)
        time.sleep(.5)
    assert gtk.wait(timeout=12)==0
    print("PASS GTK reopen and matching wire capture",flush=True)
