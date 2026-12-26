# SPDX-License-Identifier: GPL-3.0-or-later
"""PIN-10. Run --workspace --pin-load on an otherwise idle private JACK graph."""
from pathlib import Path
import math
import time


def exercise(call,invoke,voice,wait_for,wait_view,reopen):
    assert Path.cwd()==Path("/test") and not Path("/dev/snd").exists()
    route=voice()["id"]
    slots={s["id"] for s in voice()["slots"]}

    def effect():
        added,=[p for p in voice()["slots"] if p["id"] not in slots]
        return added

    # Start with a new slot per size. Each native TimingStats belongs to
    # one insert, even when Ardour gives it several copies of the plugin.
    for count in (1,2,8,16,32,64):
        call("console.insert",route=route,uri="urn:ardour:a-comp",post=False)
        fx=effect()
        assert fx["uri"]=="urn:ardour:a-comp" and fx["inputs"]==fx["outputs"]==1,fx
        target=dict(route=route,slot=fx["id"])
        call("console.pin_count",**target,count=count)
        call("console.pin_map",**target,instances=count,type="audio",incoming=[0,-1]*count,
             outgoing=[0]+[-1]*(count-1),thru=[-1])
        manual=effect()["pins"]
        assert manual["incoming"]==[[0,None]]*count and manual["outgoing"]==[[0]]+[[None]]*(count-1)
        call("transport.seek",frame=112000)
        call("transport.play",playing=True)
        wait_for(playing=True)
        call("workspace.plugin_load",visible=True,sort="route")
        wait_view(lambda v:v["plugin_load"]["ready"])
        for n in (count+1,count-1):
            assert invoke("console.pin_count",**target,count=n)["isError"]
        assert effect()["pins"]==manual
        time.sleep(1.)
        frame=call("workspace.load_frame")
        measured,=[p for p in frame["rows"] if p["slot"]==target["slot"]]
        lo,hi,mean,dev=measured["us"]
        assert 0<=lo<=mean+1e-6 and 0<hi and mean<=hi+1e-6 and math.isfinite(dev) and dev>=0,measured
        print("PIN-LOAD",count,"cycle_us",frame["cycle_us"],"min/max/mean/sd",measured["us"],flush=True)
        call("workspace.plugin_load",visible=False,sort="route")
        wait_view(lambda v:not v["plugin_load"]["pending"])
        call("transport.play",playing=False)
        wait_for(playing=False)
        if count<64:call("console.remove",**target)
    assert invoke("console.pin_count",**target,count=65)["isError"]
    assert effect()["pins"]==manual
    call("edit.undo")
    assert effect()["pins"]!=manual
    call("edit.redo")
    assert effect()["pins"]==manual
    call("session.save")
    reopen()
    assert effect()["id"]==target["slot"] and effect()["pins"]==manual
    print("PASS 64 active input maps, format boundary, live rejection, undo/redo and reopen",flush=True)
