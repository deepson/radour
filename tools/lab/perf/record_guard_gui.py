#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Private A/B punch recording with the installed GTK editor, Xvfb and Dummy.

Use the private pair from record_guard_locate.py, e.g.
    python3 -B tools/lab/perf/record_guard_gui.py --studio "$STUDIO" \
        --libardour "$D/ab/candidate/libardour.so.3" --keep-under "$D"

Xvfb and xvfb-run are resolved on PATH. The session, all captures and the
profile are disposable. No GUI hooks or transport commands are injected into
the program. XTest sends the normal editor shortcuts. The trigger uses a
visible playhead and is not a sample-accurate timestamp. For exact callback
ordering, compare record_guard_locate.py and its --halt scenario.

On End immediately followed by Home, the saved transport target is checked
before re-centering. The viewport can still show End in that case. The test
does not claim to fix editor scrolling. A timeout or any short WAV is a
failure, including when a busy test machine misses the punch window.
"""
import argparse
import ctypes as c
import hashlib
import os
from pathlib import Path
import shutil
import tempfile
import time
import xml.etree.ElementTree as ET

BASE = Path("/test/Studio")
SESSION = BASE/"Studio.ardour"
PENDING = BASE/"Studio.pending"
INSTANT = BASE/"instant.xml"
ROLES = ("Ника", "Ян")
START, END, MARK = 12013, 24516, 7317
SPP = 32


def require(ok, detail):
    if not ok:
        raise RuntimeError(detail)


def stamp(n):
    return f"a{n * 5880}"


def prepare():
    # Keep shortcuts and undo labels compatible with native controls.
    os.environ["LANG"] = os.environ["LC_ALL"] = "C.UTF-8"
    cfg = Path("home/.config/dawlab9/config")
    tree = ET.parse(cfg)
    tree.find(".//State").attrib.update({"driver":"Half Speed","device":"Sine Wave","input-latency":"4096",
                                         "buffer-size":"256"})
    tree.write(cfg)
    ui = ET.parse(INSTANT)
    ui.find("Editor").attrib.update({"zoom":str(SPP), "playhead":"3821", "lab-smooth-follow":"0",
                                     "follow-playhead":"0"})
    ui.write(INSTANT,encoding="utf-8")
    xml = ET.parse(SESSION)
    root = xml.getroot()
    xml.find("Config/Option[@name='default-time-domain']").set("value","AudioTime")
    for ext in xml.findall(".//ExtConnection"):
        ext.set("for", "Dummy;Half Speed;Sine Wave")
    uid = str(int(root.get("id-counter"))+1)
    root.set("id-counter", uid)
    for name in ("punch-in", "punch-out", "auto-play", "auto-return"):
        xml.find(f"Config/Option[@name='{name}']").set("value",str(int(name.startswith("punch-"))))
    xml.find("Locations/Location[@flags='IsSessionRange']").set("start",stamp(MARK))
    ET.SubElement(xml.find("Locations"), "Location", id=uid, name="Punch", flags="IsAutoPunch",
                  start=stamp(START), end=stamp(END), locked="0", cue="0", timestamp="1797502131")
    xml.write(SESSION,encoding="utf-8",xml_declaration=True)


def exercise(proc,x,xt,d,key):
    from gtk_stop import watch, wait_rename
    root = x.XDefaultRootWindow(d)
    def cursor():
        img = x.XGetImage(d,root,305,140,1610,1,c.c_ulong(-1),2)
        require(img,"XGetImage")
        try:
            row = c.string_at(img.contents.data,1610*4)
            red = row.find(bytes((0,0,241)))
            return 305+red//4 if red>=0 else None
        finally:
            x.XDestroyImage(img)
    def send(*keys):
        for name in keys:
            codes=[x.XKeysymToKeycode(d,x.XStringToKeysym(k.encode())) for k in name.split("+")]
            for state,order in ((1,codes),(0,reversed(codes))):
                for code in order:
                    require(code,name)
                    xt.XTestFakeKeyEvent(d,code,state,0)
        x.XFlush(d)
    for y in (282,442):
        xt.XTestFakeMotionEvent(d,-1,252,y,0)
        for down in (1,0):
            xt.XTestFakeButtonEvent(d,1,down,0)
            x.XFlush(d)
            time.sleep(.08)
    xt.XTestFakeMotionEvent(d,-1,1355,678,0)
    x.XFlush(d)
    key("Home")
    time.sleep(.2)
    home=cursor()
    print("home",home,flush=True)
    require(home and abs(home-561)<=1,"wrong start marker")
    for take,mode in enumerate(Path("modes").read_text().split(),1):
        require(cursor()==home, f"not home before {take}")
        with watch(BASE) as fd:
            send("Shift_L+space")
            wait_rename(fd,b"Studio.pending")
        limit=time.monotonic()+5
        while time.monotonic()<limit:
            pos=cursor()
            if pos and pos>=home+(END-MARK)//SPP+87:
                break
            time.sleep(.002)
        else:
            raise TimeoutError("no roll")
        with watch(BASE) as fd:
            if mode=="replace":
                send("space","End","Home")
            elif mode=="abort":
                send("space","Home","Control_L+space")
            elif mode=="return":
                send("space")
            else:
                send("space","Home")
            wait_rename(fd,b"Studio.pending")
        time.sleep(.28)
        shutil.copyfile(PENDING,f"take-{take}.pending")
        tracks=ET.parse(PENDING)
        print("TAKE",take,mode,pos,"->",cursor(),[len(tracks.findall(f"Playlists/Playlist[@name='{name}.1']/Region")) for name in ROLES],flush=True)
        if mode=="pair":
            require(cursor()==home, "missed Home")
        if mode=="replace":
            with watch(BASE) as fd:
                key("Control_L+s")
                wait_rename(fd,b"Studio.ardour")
            time.sleep(.2)
            require(ET.parse(INSTANT).find("Editor").get("playhead")==str(MARK),"End won over Home")
        if mode in ("return","abort","replace"):
            send("Home")
            time.sleep(.18)
    with watch(BASE) as fd:
        key("Control_L+s")
        wait_rename(fd,b"Studio.ardour")
    time.sleep(.2)
    key("Control_L+q")
    require(proc.wait(timeout=12)==0,"GUI shutdown")


def run(studio,work,engine):
    here=Path(__file__).resolve().parent
    template=(here.parent/"test_gui.py").read_text()
    # Connect real synthetic inputs only inside test_gui's Dummy-only
    # namespace. -P in the original harness would force silent WAVs.
    require(template.count('"-n","-P",')==1 and template.count('here/"test_gui.py"')==1
            and '"--ro-bind",tmp/"only-dummy",backend' in template,"Review isolated backend mounts")
    # Only the host-side harness gets two additional read-only mounts.
    (work/"check.py").write_text(template.replace('"-n","-P",', '"-n",'))
    template=template.replace('here/"test_gui.py"', 'tmp/"check.py"')
    point='    if scenario is not None:'
    require(template.count(point)==1,"Review new test_gui.py")
    template=template.replace(point,'''    cmd += ["--ro-bind",tmp/"private.so",(studio/"lib/ardour9/libardour.so.3").resolve(),
            "--ro-bind",here/"perf/gtk_stop.py","/gtk_stop.py"]
'''+point)
    scope={"__file__":str(here.parent/"test_gui.py"),"__name__":"capture_gui"}
    exec(compile(template,scope["__file__"],"exec"),scope)
    (work/"modes").write_text("pair replace return abort pair replace pair")
    shutil.copyfile(engine,work/"private.so")
    print("Engine SHA256", hashlib.sha256((work/"private.so").read_bytes()).hexdigest(),flush=True)
    scope["run_isolated"](studio,work,Path(__file__).resolve(),timeout=70)
    validate(work)


def validate(work):
    from record_guard import wave_data
    import struct
    directory = work / "Studio"
    require(ET.parse(directory/"instant.xml").find("Editor").get("playhead")==str(MARK),"wrong final position")
    require("bad transition" not in (work/"gui.log").read_text(errors="replace"),"bad transition")
    snapshots = []
    previous = set()
    for i, mode in enumerate((work/"modes").read_text().split(),1):
        tree = ET.parse(work/f"take-{i}.pending")
        active = {}
        for role in ROLES:
            for region in tree.findall(f"Playlists/Playlist[@name='{role}.1']/Region"):
                require(region.get("length")==stamp(END-START)+"@"+stamp(START),"truncated take")
                sid = region.attrib["source-0"]
                src = tree.find(f"Sources/Source[@id='{sid}']")
                require(src.get("captured-for")==role and src.get("natural-position")==stamp(START),"source")
                name = src.attrib["name"]
                require(Path(name).name==name,"invalid media name")
                active[region.attrib["id"]] = role,sid,name
        added = set(active)-previous
        require(previous<=set(active),"lost region")
        if mode=="abort":
            require(not added,"abort retained capture")
        else:
            require(len(added)==2 and {active[k][0] for k in added}==set(ROLES),"roles")
            snapshots.append(added)
        previous = set(active)
    history=ET.parse(directory/"Studio.history").findall("UndoTransaction")
    require([set(node.get("id") for node in action.findall(".//Regions/Add")) for action in history]==snapshots,
            "undo transaction differs from captured pair")
    media=directory/"interchange/Studio/audiofiles"
    require(len({v[2] for v in active.values()})==len(active)==len(list(media.glob("Take*.wav"))),"orphan WAV")
    for role, sid, name in active.values():
        pcm=wave_data((media/name).read_bytes(),END-START)
        samples=struct.unpack(f"<{END-START}f",pcm)
        require(all(abs(v)<=1 for v in samples) and max(map(abs,samples[-256:]))>.01,"silent tail")
    require(not (directory/"Studio.pending").exists(),"pending remains")
    saved=ET.parse(directory/"Studio.ardour")
    require({reg.attrib["id"]:reg.attrib["source-0"] for role in ROLES
             for reg in saved.findall(f"Playlists/Playlist[@name='{role}.1']/Region")}==
            {k:v[1] for k,v in active.items()},"saved IDs")
    print("PASS GUI",len(snapshots),"paired captures,",len(active),"non-silent WAVs and one abort")


if __name__=="__main__":
    cli=argparse.ArgumentParser(description=__doc__,allow_abbrev=False)
    cli.add_argument("--studio",required=True,type=Path)
    cli.add_argument("--libardour",required=True,type=Path)
    cli.add_argument("--keep-under",required=True,type=Path)
    args=cli.parse_args()
    work=Path(tempfile.mkdtemp(prefix="punch-gui-",dir=args.keep_under.resolve(strict=True)))
    print("Scratch",work,flush=True)
    run(args.studio.resolve(strict=True),work,args.libardour.resolve(strict=True))
