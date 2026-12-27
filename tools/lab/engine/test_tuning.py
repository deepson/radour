# SPDX-License-Identifier: GPL-3.0-or-later
"""ROLL-09. Native modes, Scala keyboard tuning overlay and actual MIDI output."""
from pathlib import Path
import select
import subprocess as sp
import time
import xml.etree.ElementTree as ET


def exercise(call,invoke,view,wait_for,completed,smf,key,click,control,shot,
             app,children,launch,references,width,height):
    assert Path.cwd()==Path("/test") and not Path("/dev/snd").exists()
    path,=set(Path("exports").glob("dawlab-*/Studio/Studio.ardour"))-references
    folder=path.parent/"Import"
    folder.mkdir(exist_ok=True)
    scl="Five.scl"
    kbm="Keys.KBM"
    scale="! Scala test\nFive notes\n5\n9/8\n386.313714\n3/2 ! fifth\n5/3\n2\n"
    layout="! C4 300 Hz, E4 450 Hz\n7\n48\n84\n60\n64\n450.0\n5\n0\nx\n1\n2\n3\nX\n4\n"
    def put(name,text):
        (folder/name).write_text(text)
    put(scl,scale)
    put(kbm,layout)
    put("Twelve.SCL","Equal\n12\n"+"".join(f"{n*100}.\n" for n in range(1,13)))
    put("Zero.kbm","0\n62\n80\n60\n60\n300\n0\n")
    def music():
        return call("music.snapshot")
    def tuning():
        return music()["tuning"]
    def keyboard():
        return view()["piano"]["tuning"]
    def apply(scl="",kbm=""):
        call("music.tuning",before=tuning()["id"],scl=scl,kbm=kbm)
        return tuning()
    initial=music()
    original=initial["tuning"]
    assert original["id"]=="default" and original["keys"][60]==[2,0,261625565],original["keys"][60]
    assert original["keys"][61][0]==0 and original["keys"][69]==[1,9,440000000]
    clips=initial["clips"]
    def export(label):
        call("export.midi",routes=[clips[0]["track"]],start=0,end=768000,label=label)
        return smf(completed())
    def pcm(label):
        call("export.start",label=label,start=0,end=192000,format="wav",bits=32,normalize=False,peak=-1.,dither=False,routes=[])
        for _ in range(240):
            job=call("session.status")["export"]
            if job and job["state"]!="running":break
            time.sleep(.075)
        assert job["state"]=="finished",job
        output,=(path.parent/"export"/label).glob("*.wav")
        data=output.read_bytes()
        assert data[:4]==b"RIFF" and data[8:12]==b"WAVE"
        i=12
        while i<len(data):
            size=int.from_bytes(data[i+4:i+8],"little")
            if data[i:i+4]==b"data":
                payload=data[i+8:i+8+size]
                assert len(payload)==size==192000*2*4 and any(payload)
                return payload
            i+=8+size+size%2
        raise AssertionError("no audio")
    master=pcm("BeforeMap")
    reference=export("BeforeScala")
    assert any(e[1]>>4==9 and e[3]>0 for e in reference)
    call("session.key",root=2,intervals=1709)
    native=tuning()
    for k,(mark,step,freq) in enumerate(native["keys"]):
        pc=(k-2)%12
        assert mark==(2 if pc==0 else (1709>>pc)&1)
        assert step==k-62 and freq==round(440e6*2**((k-69)/12))
    assert apply("Twelve.SCL")["keys"][0][2]==original["keys"][0][2]
    assert [v[2] for v in tuning()["keys"]]==[v[2] for v in original["keys"]]
    direct=apply(scl,"Zero.kbm")["keys"]
    assert direct[60]==[-1,0,0] and direct[63]==[1,3,450000000] and direct[65]==[2,5,600000000]
    assert apply()==native
    rev=view()["revision"]
    for bad in ({"scl":"../Five.scl"},{"scl":"/tmp/Five.scl"},{"kbm":kbm},{"scl":"Missing.scl"},
                {"scl":scl,"before":"stale"},{"scl":scl,"kbm":"Missing.kbm"}):
        assert invoke("music.tuning",**dict(dict(before="default",scl="",kbm=""),**bad))["isError"],bad
    for bad in (scale.replace("9/8","3/0"),scale.replace("3/2","3//2"),scale.replace("5\n","129\n"),
                scale.replace("386.313714","nan"),scale+"3/4\n",scale.replace("\n2\n","\n1/2\n"),"a"*16385):
        put("Wrong.scl",bad)
        assert invoke("music.tuning",before="default",scl="Wrong.scl",kbm="")["isError"]
    for bad in (layout.replace("64\n","61\n"),layout.replace("48\n","86\n"),layout.replace("450.0","-12"),
                layout+"0\n",layout.replace("5\n0","5\n.5"),layout.replace("7\n","6\n")):
        put("Wrong.kbm",bad)
        assert invoke("music.tuning",before="default",scl=scl,kbm="Wrong.kbm")["isError"]
    (folder/"Link.scl").symlink_to(scl)
    assert invoke("music.tuning",before="default",scl="Link.scl",kbm="")["isError"]
    # The export copy itself intentionally refuses any symlink left inside the session.
    (folder/"Link.scl").rename(Path("probe-link"))
    call("transport.play",playing=True)
    wait_for(playing=True)
    assert invoke("music.tuning",before="default",scl=scl,kbm=kbm)["isError"]
    call("transport.play",playing=False)
    wait_for(playing=False)
    assert view()["revision"]==rev and tuning()==native
    call("transport.seek",frame=0)
    print("PASS session key, equal temperament, direct map, invalid files, stale and rolling rejection",flush=True)
    key("F8")
    shot("scala-roll")
    print("RESULT keyboard",keyboard(),view()["notice"],flush=True)
    click(472,168)
    shot("scala-list")
    print("RESULT open",keyboard(),view()["notice"],flush=True)
    assert keyboard() is not None
    click(106,340)
    click(276,368)
    draft=keyboard()["draft"]
    assert draft=={"before":"default","scl":scl,"kbm":kbm},draft
    assert tuning()==native
    key("Return")
    shot("scala-applied")
    custom=tuning()
    print("RESULT scale",custom["scl"],custom["kbm"],custom["keys"][53:68],view()["notice"],flush=True)
    assert custom["scl"]==scl and custom["kbm"]==kbm
    mapping=[0,None,1,2,3,None,4]
    ratios=[1,9/8,2**(386.313714/1200),3/2,5/3]
    assert len(custom["keys"])==128
    for i,cell in enumerate(custom["keys"]):
        period,offset=divmod(i-60,7)
        degree=mapping[offset]
        if i<48 or i>84 or degree is None:
            assert cell==[-1,0,0],(i,cell)
        else:
            assert cell[:2]==[2 if degree==0 else 1,degree+period*5]
            assert abs(cell[2]-300e6*ratios[degree]*2**period)<=.501,(i,cell)
    assert custom["keys"][59]==[1,-1,250000000] and custom["keys"][64]==[1,3,450000000]
    key("Right")
    assert keyboard()["first"]==60
    key("Left")
    assert keyboard()["first"]==48
    key("Escape")
    assert keyboard() is None
    shot("scala-highlight")
    assert music()["clips"]==clips and export("WithScala")==reference and pcm("AfterMap")==master
    print("PASS 128 calculated keys incl. negative periods, unmapped keys. Identical",len(reference),"MIDI events and 192000 stereo frames",flush=True)
    call("edit.undo")
    assert tuning()==native
    call("edit.redo")
    assert tuning()==custom
    click(472,168)
    time.sleep(.5)
    click(276,340)
    assert keyboard()["draft"]["kbm"]==""
    call("edit.undo")
    assert tuning()==native
    rev=view()["revision"]
    key("Return")
    assert view()["revision"]==rev and tuning()==native
    assert keyboard()["draft"]["before"]==custom["id"]
    shot("scala-conflict")
    key("Escape")
    call("edit.redo")
    assert tuning()==custom
    call("session.save")
    click(width-17,14)
    assert app.wait(timeout=20)==0
    node=ET.parse(path).find(".//RadourTuning")
    assert node.get("scl")==scl and node.get("kbm")==kbm
    assert "9/8" in node.get("steps") and "x" in node.get("map")
    (folder/scl).rename(folder/"moved.scale")
    (folder/kbm).rename(folder/"moved.keys")
    Path("tuning.lua").write_text("""
        local function tuning() return daw.music.snapshot({}).tuning end
        local custom=tuning()
        assert(custom.scl=="Five.scl" and custom.kbm=="Keys.KBM")
        assert(custom.keys[65][3]==450000000 and custom.keys[62][1]==-1)
        daw.music.tuning({before=custom.id,scl="",kbm=""})
        local d=tuning()
        assert(d.id=="default" and d.keys[63][1]==2 and d.keys[70][3]==440000000)
        daw.edit.undo({})
        assert(tuning().id==custom.id)
        daw.edit.redo({})
        assert(tuning().id=="default")
        return #custom.keys
    """)
    script=sp.Popen(launch[:3]+[str(path.absolute()),"--live","--lua","/test/tuning.lua"],stdout=sp.PIPE,text=True)
    children.append(script)
    assert select.select([script.stdout],[],[],18)[0] and float(script.stdout.readline())==128
    time.sleep(.6)
    click(width-17,14)
    assert script.wait(timeout=20)==0
    print("PASS stale GUI draft prevented, independent XML, Lua reopen and reset to session key after moving both files",flush=True)
