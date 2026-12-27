# SPDX-License-Identifier: GPL-3.0-or-later
"""MIDI-07. Run with test_live_ui.py --workspace --midi-sysex --launcher --dpi 2."""
from pathlib import Path
import json
import select
import subprocess as sp
import time


def exercise(call,invoke,key,wait_view,wait_for,children,click,width,app,launch,references,shot,control):
    assert Path.cwd()==Path("/test") and not Path("/dev/snd").exists()
    client=sp.Popen(["/sysex"],stdin=sp.PIPE,stdout=sp.PIPE,text=True)
    children.append(client)
    assert select.select([client.stdout],[],[],5)[0]
    assert client.stdout.readline().strip()=="ready"

    def send(command):
        client.stdin.write(command)
        client.stdin.flush()

    def received(count):
        send("p")
        assert select.select([client.stdout],[],[],5)[0]
        sent,*rows=json.loads(client.stdout.readline())
        assert sent==count,sent
        return rows

    def packet(tag,length):
        return [240,125,tag]+[(tag*17+i*11)&127 for i in range(3,length-1)]+[247]

    expected=[[148,62,107],packet(1,7),[180,1,87],packet(2,47),[231,41,70],
              packet(3,107),packet(4,251),[240,125,247],[132,62,39]]
    count=len(expected)
    packets=[p for p in expected if p[0]==240]

    def brief(rows):
        return [(len(p),p[:3]) for p in rows]

    call("console.create",kind="midi",channels=1,count=1,name="Piano",master=True)
    tid=next(t["id"] for t in call("console.snapshot")["strips"] if t["name"]=="Piano")
    key("m",alt=True,shift=True)
    key("F5")
    time.sleep(.5)

    def toggle(output,on):
        banks=dict(enabled=True,sources="tracks" if output else "apps",targets="apps" if output else "tracks",row=0,column=0)
        grid=call("workspace.midi_connections",**banks)["connections"]
        track="Piano  ·  1"
        banks["row"]=grid["sources_list"].index(track if output else "Packet:source")
        banks["column"]=grid["targets_list"].index("Packet:monitor" if output else track)
        selected=call("workspace.midi_connections",**banks)["connections"]
        assert selected["connected"]!=on
        key("Return")
        wait_view(lambda v: v["connections"] and v["connections"]["connected"]==on)
        key("Escape")

    def log(input,visible):
        call("workspace.midi_log",visible=visible,route=tid,input=input,channel=0,decimal=False,
             delta=False,enabled=True,follow=True,lines=500)
        wait_view(lambda v:v["midi_log"]["ready"]==visible)

    def trace():
        data=call("workspace.midi_events")
        assert data["dropped"]==0
        return [(n,b) for _,n,b in data["events"] if b[0]&240!=176 or b[1]==1]

    toggle(False,True)
    log(True,True)
    send("s")
    time.sleep(.8)
    assert received(count)==[]
    before=trace()
    print("RESULT incoming SysEx",[(n,len(b),b[:3]) for n,b in before],flush=True)
    assert before==[(len(p),p) for p in expected]
    shot("sysex-input")

    def view(kind,channel,count):
        call("workspace.midi_view",kind=kind,channel=channel)
        wait_view(lambda v: v["midi_log"]["shown"]==count and v["midi_log"]["kind"]==kind
                  and v["midi_log"]["midi_channel"]==channel)
        assert trace()==before

    # The selectors next to the port change only the display. Right click
    # steps backwards; choosing a system status clears the channel filter.
    click(1084,475)
    wait_view(lambda v: v["midi_log"]["kind"]=="notes" and v["midi_log"]["shown"]==2)
    click(1178,475)
    wait_view(lambda v: v["midi_log"]["midi_channel"]==0 and v["midi_log"]["shown"]==0)
    for _ in range(3):
        click(1084,475,3)
    wait_view(lambda v: v["midi_log"]["kind"]=="sysex" and v["midi_log"]["shown"]==len(packets))
    assert trace()==before
    view("notes",4,2)
    view("cc",4,1)
    view("pitch",7,1)
    view("all",4,3)
    view("sysex",-1,len(packets))
    assert invoke("workspace.midi_view",kind="sysex",channel=4)["isError"]
    shot("sysex-filter")
    log(True,False)
    assert invoke("workspace.midi_view",kind="all",channel=-1)["isError"]

    call("workspace.record_target",route=tid)
    call("transport.seek",frame=0)
    key("space",shift=True)
    wait_for(recording=True,playing=True)
    wait_view(lambda v:v["midi_take"]==tid)
    send("s")
    time.sleep(.9)
    key("space")
    wait_for(recording=False,playing=False)
    wait_view(lambda v:v["midi_take"] is None and not v["busy"])
    call("workspace.record_target",route="")
    assert received(2*count)==[]
    take,=[c for c in call("music.snapshot")["clips"] if c["track"]==tid]
    print("RESULT take",take["notes"][:2],take["cc"][:2],take["expression"][:2],flush=True)
    call("edit.undo")
    assert not [c for c in call("music.snapshot")["clips"] if c["track"]==tid]
    call("edit.redo")
    toggle(False,False)
    toggle(True,True)
    log(False,True)
    call("workspace.midi_view",kind="sysex",channel=-1)
    call("transport.seek",frame=0)
    call("transport.play",playing=True)
    wait_for(playing=True)
    time.sleep(1.7)
    call("transport.play",playing=False)
    wait_for(playing=False)
    time.sleep(.25)
    rows=received(2*count)
    played=trace()
    print("RESULT wire replay",brief([m[1:] for m in rows]),flush=True)
    print("RESULT monitor",[(n,len(b),b[:3]) for n,b in played],flush=True)
    def verify(data,gtk=False):
        assert [r[1:] for r in data]==expected,brief([r[1:] for r in data])
        for i,r in enumerate(data):
            assert abs(r[0]-data[0][0]-i*3000)<=25,(gtk,i,r[0]-data[0][0])

    verify(rows)
    assert played==before
    view("sysex",-1,len(packets))
    log(False,False)
    toggle(True,False)
    call("console.monitor",route=tid,choice=3,scope="single",routes=[])
    click(width-17,14)
    assert app.wait(timeout=20)==0
    saved,=set(Path("exports").glob("dawlab-*/Studio/Studio.ardour"))-references
    media=saved.parent/"interchange/Studio/midifiles"
    payload,=[p.read_bytes() for p in media.glob("Piano*.mid") if p.stat().st_size>330]
    for p in packets:
        # SMF places a variable-length size between F0 and its data.
        assert payload.count(bytes(p[1:]))==1
    if Path("/gtk/start.sh").is_file():
        from runpy import run_path
        def test_input(port):
            sp.run(["jack_connect","Packet:source",port],timeout=5,check=True)
            time.sleep(.35)
            start=len(received(2*count))
            send("s")
            time.sleep(.85)
            verify(received(3*count)[start:],True)
            sp.run(["jack_disconnect","Packet:source",port],timeout=5,check=True)
            print("PASS GTK input to monitored MIDI output preserves nine events",flush=True)
        run_path("/midi_ensemble.py")["gtk_replay"](
            saved,children,key,control,click,shot,lambda:received(2*count),lambda at:received(2*count)[at:],
            verify,"Packet:monitor",test_input)
    assert client.communicate("q",timeout=8) and client.returncode==0
    print("PASS trace, capture, undo/redo, native replay and SMF of five inert SysEx messages",flush=True)
