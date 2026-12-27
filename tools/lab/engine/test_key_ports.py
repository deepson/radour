# SPDX-License-Identifier: GPL-3.0-or-later
"""PIN-06, IO-10. Run via --workspace --key-ports --launcher --dpi 2."""
from pathlib import Path
import math
import subprocess as sp
import time
import xml.etree.ElementTree as ET


def exercise(call, invoke, key, click, double, wait_for, page, shot, voice, effects, reopen, children, control):
    assert Path.cwd()==Path("/test") and not Path("/dev/snd").exists()

    def start():
        probe=sp.Popen(["/keyprobe"],stdin=sp.PIPE,stdout=sp.PIPE,text=True)
        children.append(probe)
        assert probe.stdout.readline().strip()=="ready"
        return probe

    def wiring():
        return sp.check_output(["jack_lsp","-c"],text=True,timeout=4)

    def linked(name):
        lines=wiring().splitlines()
        return any(line=="KeyProbe:"+name and lines[j+1].strip().startswith("DAW Lab:SC Ника/")
                   for j,line in enumerate(lines[:-1]))

    def peak():
        probe.stdin.write("p")
        probe.stdin.flush()
        return float(probe.stdout.readline())

    def signal():
        call("transport.seek",frame=112000)
        time.sleep(.28)
        peak()
        call("transport.play",playing=True)
        wait_for(playing=True)
        time.sleep(1.1)
        high=peak()
        call("transport.play",playing=False)
        wait_for(playing=False)
        return high

    def detector():
        p=effects()[0]["pins"]
        assert "external_sc" not in p and "sc_hints" not in p and "KeyProbe" not in str(p)
        return p["external_count"]

    def panel():
        key("F4")
        page("mixer")
        time.sleep(.5)
        double(350,235)
        time.sleep(.5)
        click(930,66)
        time.sleep(.45)

    def jack():
        click(684,69)
        click(686,92)
        time.sleep(.45)

    def ports():
        key("a",alt=True,shift=True)
        key("F5")
        time.sleep(.45)
        def grid(bank):
            return call("workspace.connections",enabled=True,sources=bank,targets="tracks",row=0,column=0)["connections"]["sources_list"]
        devices,apps=grid("devices"),grid("apps")
        print("DETECTOR",devices,apps,flush=True)
        key("Escape")
        return (134+21*devices.index("KeyProbe:capture_key"),
                153+21*(len(devices)+apps.index("KeyProbe:envelope")),
                153+21*(len(devices)+len(apps)-2))

    probe=start()
    device,app,offline=ports()
    grid=dict(enabled=True,sources="tracks",targets="apps",row=0,column=0)
    info=call("workspace.connections",**grid)["connections"]
    call("workspace.connections",**dict(grid,row=info["sources_list"].index("Ника  ·  1"),
                                        column=info["targets_list"].index("KeyProbe:measure")))
    key("Return")
    time.sleep(.45)
    key("Escape")
    assert "Ника/audio_out 1" in wiring()
    fx=effects()[0]
    target=dict(route=voice()["id"],slot=fx["id"])
    call("console.pin_sidechain",**target,enabled=True)
    for label,value in [("attack",1.),("release",60.),("threshold",-43.),("sidechain",1.),("ratio",8.)]:
        port=next(p for p in fx["controls"] if label in p["label"].lower())
        call("console.value",**target,index=port["index"],value=value)
    assert detector()==[0]
    dry=signal()
    assert dry>.001,dry
    panel()
    jack()
    shot("key-devices")
    click(688,device)
    time.sleep(.45)
    assert detector()==[1] and linked("capture_key"),wiring()
    assert invoke("console.pin_sidechain",**target,enabled=False)["isError"]
    call("console.pin_ports",**target,count=2)
    for _ in range(10):
        assert detector()==[1,0] and linked("capture_key")
        call("edit.undo")
        assert detector()==[1] and linked("capture_key")
        call("edit.redo")
    call("edit.undo")
    print("PASS ten detector port undo/redo cycles while the first key stays connected",flush=True)
    wet=signal()
    assert 0<wet<dry*.45,(dry,wet)
    print("PASS virtual capture input, peak change in dB",20*math.log10(wet/dry),flush=True)
    # No detector contribution to the audio path with the main pin disconnected.
    call("console.pin_wire",**target,type="audio",path="in",instance=0,pin=0,channel=0,enabled=False)
    assert signal()<1.e-6
    call("edit.undo")
    jack()
    click(688,device)
    time.sleep(.4)
    assert detector()==[0]
    jack()
    click(688,app)
    time.sleep(.4)
    assert detector()==[1] and linked("envelope"),wiring()
    assert signal()<dry*.45
    print("PASS no key leakage and separate JACK application input",flush=True)
    jack()
    click(688,device)
    time.sleep(.4)
    assert detector()==[2]
    call("session.save")
    probe.communicate("q",timeout=4)
    saved=reopen()
    hints=ET.parse(saved).findall(".//Processor/Extra/RadourPortHints/Hint")
    assert sorted(h.get("name") for h in hints)==["KeyProbe:capture_key","KeyProbe:envelope"]
    assert detector()==[0]
    # The disconnected labels still belong to this sidechain. The user
    # can either reconnect or explicitly forget them before removing it.
    rev=call("workspace.status")["revision"]
    assert invoke("console.pin_sidechain",**target,enabled=False)["isError"]
    assert call("workspace.status")["revision"]==rev and detector()==[0]
    panel()
    jack()
    shot("key-offline")
    rev=call("workspace.status")["revision"]
    click(773,offline)
    assert call("workspace.status")["revision"]==rev
    control(True,b"Shift_L")
    click(773,offline)
    control(False,b"Shift_L")
    time.sleep(.45)
    assert call("workspace.status")["revision"]==rev+1 and detector()==[0]
    assert invoke("console.pin_sidechain",**target,enabled=False)["isError"]
    assert call("workspace.status")["revision"]==rev+1 and detector()==[0]
    call("session.save")
    copies=set(Path("exports").glob("dawlab-*/Studio/Studio.ardour"))-{saved}
    assert any([h.get("name") for h in ET.parse(f).findall(".//Processor/Extra/RadourPortHints/Hint")]==["KeyProbe:envelope"] for f in copies)
    print("PASS ordinary click leaves labels intact, Shift forgets only one missing detector port",flush=True)
    jack()
    shot("key-forgotten")
    probe=start()
    click(730,92)
    shot("key-back")
    assert detector()==[0] and "KeyProbe:envelope" in wiring()
    click(688,app)
    time.sleep(.4)
    assert detector()==[1] and linked("envelope"),wiring()
    jack()
    click(688,app)
    time.sleep(.4)
    assert detector()==[0]
    call("session.save")
    probe.communicate("q",timeout=4)
    call("console.pin_sidechain",**target,enabled=False)
    assert not effects()[0]["pins"]["sidechain"]
    call("edit.undo")
    assert detector()==[0]
    print("PASS offline labels block removal until explicitly cleared, removal and undo after disconnect",flush=True)
