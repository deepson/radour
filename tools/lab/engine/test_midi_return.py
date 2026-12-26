# SPDX-License-Identifier: GPL-3.0-or-later
"""IO-03. Route through an independent JACK client, capture and replay."""
from pathlib import Path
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
    assert all(n[4]==5 for n in take["notes"])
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
    call("session.save")
    print("PASS virtual sequencer, captured transposed MIDI, channel, CC, timing, replay without loop",flush=True)
