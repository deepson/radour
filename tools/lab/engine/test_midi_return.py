# SPDX-License-Identifier: GPL-3.0-or-later
"""IO-03. Route through an independent JACK client, capture and replay."""
from pathlib import Path
import array
import subprocess as sp
import time


def exercise(call, key, wait_view, wait_for, children):
    assert Path.cwd()==Path("/test") and not Path("/dev/snd").exists()
    client=sp.Popen(["/transpose"],stdin=sp.PIPE,stdout=sp.PIPE,text=True)
    children.append(client)
    assert client.stdout.readline().strip()=="ready"
    call("console.create",kind="midi",channels=1,count=1,name="Piano",master=True)
    tracks=call("console.snapshot")["strips"]
    keys,piano=[next(t["id"] for t in tracks if t["name"]==name) for name in ("Keys","Piano")]
    key("m",alt=True,shift=True)
    key("F5")
    time.sleep(.5)

    def toggle(output,on):
        banks=dict(enabled=True,sources="tracks" if output else "apps",targets="apps" if output else "tracks",row=0,column=0)
        grid=call("workspace.midi_connections",**banks)["connections"]
        banks["row"]=grid["sources_list"].index("Keys  ·  1" if output else "Transpose:to-synth")
        banks["column"]=grid["targets_list"].index("Transpose:from-keys" if output else "Piano  ·  1")
        selected=call("workspace.midi_connections",**banks)["connections"]
        assert selected["connected"]!=on
        assert selected["source" if output else "target"]==dict(route=keys if output else piano,channel=0)
        key("Return")
        wait_view(lambda v: v["connections"] and v["connections"]["connected"]==on)

    toggle(True,True)
    toggle(False,True)
    key("Escape")
    assert not any(t["midi_patch"] for t in call("console.snapshot")["strips"])
    def select(source,mask):
        call("console.midi_filter",route=piano,source=source,mode="filter",mask=mask)

    # The source clip is on channel 1, but the client only receives 16.
    # It returns notes/CCs on 6 mixed with simultaneous extras on 9.
    call("console.midi_filter",route=keys,source="playback",mode="force",mask=32768)
    select("input",32)
    call("workspace.record_target",route=piano)
    call("transport.seek",frame=0)
    key("space",shift=True)
    wait_for(recording=True,playing=True)
    wait_view(lambda v:v["midi_take"]==piano)
    time.sleep(2.45)
    key("space")
    wait_for(recording=False,playing=False)
    wait_view(lambda v:v["midi_take"] is None and not v["busy"])
    take,=[c for c in call("music.snapshot")["clips"] if c["track"]==piano]
    print("RESULT external take",take["notes"][:11],[cc for cc in take["cc"] if cc[2] in (32,72)],flush=True)
    assert all(n[4]==5 and n[1]!=24 for n in take["notes"])
    assert not any(cc[1]==73 and cc[3]==8 for cc in take["cc"])
    # Align to the second onset so that the loop's whole-buffer latency is
    # independent of PipeWire quantum and of the transport's first cycle.
    seq=[]
    for pitch,vel in [(68,78),(72,71),(75,64),(77,85),(75,78),(72,71),(68,64)]:
        seq.append(next(n for n in take["notes"] if n[1]==pitch and n[3]==vel and (not seq or n[0]>seq[-1][0])))
    assert all(abs(n[0]-seq[0][0]-i*960)<=2 and abs(n[2]-760)<=2 for i,n in enumerate(seq)),seq
    assert any(cc[1:]==[74,72,5] and abs(cc[0]-seq[3][0])<=2 for cc in take["cc"])
    call("workspace.record_target",route="")
    toggle(False,False)
    toggle(True,False)
    key("Escape")
    assert client.communicate("\n",timeout=8) and client.returncode==0
    call("transport.seek",frame=0)
    call("transport.play",playing=True)
    wait_for(playing=True)
    time.sleep(.75)
    call("transport.play",playing=False)
    wait_for(playing=False)
    # Listen only to the recorded track, with the JACK client gone.
    # Prove the native MIDI input pin gates the audio, independently of
    # the channel/CC assertions above and of transport state alone.
    def synth():
        strip=next(t for t in call("console.snapshot")["strips"] if t["id"]==piano)
        return next(p for p in strip["slots"] if p["kind"]=="instrument")

    def render(label):
        call("export.start",label=label,start=0,end=96000,format="wav",bits=32,
             normalize=False,peak=-1.,dither=False,routes=[piano])
        for _ in range(160):
            job=call("session.status")["export"]
            if job and job["state"]!="running":break
            time.sleep(.075)
        assert job["state"]=="finished",job
        path,=Path("exports").glob(f"dawlab-*/Studio/export/{label}/*.wav")
        data=array.array("f",sp.check_output(["ffmpeg","-v","error","-nostdin","-i",path,
                                             "-map","0:a:0","-f","f32le","-"],timeout=8))
        assert len(data)==96000*2
        # Exclude any release tail left by the preceding transport stop.
        return max(map(abs,data[96000:]))

    fx=synth()
    assert fx["pins"]["midi"]["incoming"]==[[0]],fx
    dry=render("Recorded")
    select("playback",1)
    assert synth()["pins"]==fx["pins"]
    filtered=render("Filtered")
    call("edit.undo")
    assert next(c for c in call("music.snapshot")["clips"] if c["track"]==piano)==take
    call("console.pin_wire",route=piano,slot=fx["id"],type="midi",path="in",
         instance=0,pin=0,channel=0,enabled=False)
    assert synth()["pins"]["midi"]["incoming"]==[[None]]
    missing=render("Unplugged")
    call("edit.undo")
    assert synth()["pins"]==fx["pins"]
    restored=render("Restored")
    print("RESULT recorded MIDI stem peaks",dry,filtered,missing,restored,flush=True)
    assert min(dry,restored)>.001 and max(filtered,missing)<1.e-6
    filters=next(t["midi_filter"] for t in call("console.snapshot")["strips"] if t["id"]==piano)
    assert filters["input"]==dict(mode="filter",mask=32) and filters["playback"]["mode"]=="all"
    call("session.save")
    print("PASS MIDI 1→16, return 6+9, record only 6, transposition, CC, timing, replay and stem silence",flush=True)
