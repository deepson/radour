#!/usr/bin/env python3
"""Create a new, relocatable synthetic Ardour session. Never overwrite an existing one."""
# SPDX-License-Identifier: GPL-3.0-or-later
import argparse
import base64
from pathlib import Path
import shutil
import subprocess
import tempfile
import wave
import xml.etree.ElementTree as ET

from test_pcm import run, STUDIO_BIN

source = Path(__file__).resolve().parents[2] / "rust-daw/examples"
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("destination", type=Path)
parser.add_argument("--bin", type=Path, default=STUDIO_BIN)
parser.add_argument("--workspace", action="store_true", help="Build the six-track live workspace fixture")
args = parser.parse_args()
folder, binaries = args.destination.absolute(), args.bin.absolute()
if folder.exists():
    raise SystemExit("The destination must be a new session directory.")
if args.workspace and (folder.with_suffix(".roles.ass").exists() or folder.with_suffix(".mkv").exists()):
    raise SystemExit("Choose a directory with unused media names.")
name = folder.name
folder.parent.mkdir(exist_ok=True, parents=True)
with tempfile.TemporaryDirectory() as temp:
    tmp = Path(temp)
    run(tmp / "create", binaries / "dawlab9-new_session", "-m", "2", "-s", "48000", folder)
    lua = tmp / "prepare.lua"
    lua.write_text("""
assert(load_session(arg[1],arg[2]))
local order = ARDOUR.PresentationInfo.max_order
local function track(name)
  return Session:new_audio_track(1,2,ARDOUR.RouteGroup(),1,name,order,ARDOUR.TrackMode.Normal,true):front()
end
local function effect(t,uri)
  local p = ARDOUR.LuaAPI.new_plugin(Session,uri,ARDOUR.PluginType.LV2,"")
  if not p:isnil() then t:add_processor_by_index(p,0,nil,true) end
end
local a=track("Ника")
local b=track("Ян")
local m=track("Этюд")
effect(a,"urn:ardour:a-eq")
effect(b,"urn:ardour:a-comp")
local keys=ARDOUR.LuaAPI.new_plugin_info("https://community.ardour.org/node/7596",ARDOUR.PluginType.LV2)
Session:new_midi_track(ARDOUR.ChanCount(ARDOUR.DataType("midi"),1),ARDOUR.ChanCount(ARDOUR.DataType("audio"),2),false,keys,nil,ARDOUR.RouteGroup(),1,"Keys",order,ARDOUR.TrackMode.Normal,true)
assert(Session:save_state('')==0)
close_session()
""", encoding="utf-8")
    if args.workspace:
        lua.write_text(lua.read_text().replace('local keys=', '''
effect(a,"urn:ardour:a-comp")
local room=track("Комната")
local hit=track("Акценты")
effect(room,"urn:ardour:a-eq")
effect(hit,"urn:ardour:a-comp")
local keys='''), encoding="utf-8")
    run(tmp / "tracks", binaries / "ardour9-lua", lua, folder, name, **(
        {"lv2": binaries.parent/"lib/ardour9/LV2"} if args.workspace else {}))

path = folder / (name + ".ardour")
xml = ET.parse(path)
root = xml.getroot()
counter = int(root.get("id-counter"))
def uid():
    global counter
    counter += 1
    return str(counter)

roles = ("Ника", "Ян")
routes = {r.get("name"): r for r in xml.findall("Routes/Route")}
sound = folder / "interchange" / name / "audiofiles" / "Etude.wav"
shutil.copyfile(source / "Etude.wav", sound)
with wave.open(str(sound)) as audio:
    assert audio.getnchannels() == 1 and audio.getframerate() == 48000
    ticks = int(xml.find("TempoMap").get("superclocks-per-second"))
    end = f"a{audio.getnframes() * ticks // audio.getframerate()}"
sid = uid()
ET.SubElement(xml.find("Sources"), "Source", name=sound.name, type="audio",
              channel="0", id=sid, flags="CanRename", origin="", gain="1")
region = {"name":"Этюд", "type":"audio", "channels":"1", "start":"a0",
          "length":end+"@a0", "opaque":"1", "muted":"0", "scale-amplitude":"0.40",
          "source-0":sid, "master-source-0":sid}
ET.SubElement(xml.find("Regions"), "Region", region, id=uid()).set("whole-file","1")
music = routes["Этюд"].get("id")
playlist = xml.find(f"Playlists/Playlist[@orig-track-id='{music}']")
ET.SubElement(playlist, "Region", region, id=uid()).set("whole-file", "0")
location = xml.find("Locations/Location[@flags='IsSessionRange']")
if location is None:
    location = ET.SubElement(xml.find("Locations"), "Location", id=uid(), name="session", flags="IsSessionRange", locked="0")
location.set("start","a0")
location.set("end",end)
root.set("session-range-is-free","0")
extra = root.find("Extra")
if extra is None:
    extra = ET.SubElement(root,"Extra")
captions = folder / "Studio.ass"
captions.write_text((source / "Studio.ass").read_text(encoding="utf-8")
                    .replace(",Vocal,",",Ника,").replace(",Bass,",",Ян,").replace(",Анна,",",Ян,"), encoding="utf-8")
settings = {"lead-ms":"2000", "offset-ms":"0", "match":"1", "lane":"0", "visible":"0", "pattern":""}
dub = ET.SubElement(extra, "DAWLabSubtitles", settings, source=str(captions), version="1")
ET.SubElement(dub,"Chunk").text = base64.b64encode(captions.read_bytes()).decode()
ui = extra.find("UI")
if ui is None:
    ui = ET.SubElement(extra,"UI")
objects = ET.SubElement(ui,"GUIObjectState")
for i, track in enumerate((*roles, "Этюд", "Keys")):
    route = routes[track]
    route.find("PresentationInfo").set("color",str((0x208D8AFF,0xCE884DFF,0xA276A6FF,0x556A91FF)[i]))
    ET.SubElement(objects, "Object", id="rtav "+route.get("id"), height=str((95,110,125,75)[i]))
    if track in roles:
        item = ET.SubElement(dub, "Track", settings, id=route.get("id"))
        item.set("visible","1")
        item.set("lane","1" if track==roles[0] else "0")
if args.workspace:
    # Keep media inside the example. No launch-time connection to physical inputs.
    dub.set("source", captions.name)
    dub.set("visible", "1")
    for route in routes.values():
        for port in route.findall("IO/Port"):
            for conn in port.findall("Connection"):
                if ":" in conn.get("other",""):
                    port.remove(conn)
    def stamp(ms):
        return "a"+str(ms*ticks//1000)
    for i,(track, color, spans) in enumerate((
        ("Ника",0xb74d46ff,[(2300,3400),(3500,6200),(9100,11800),(12300,12900),(15200,15800)]),
        ("Ян",0xab8553ff,[(3500,4250),(7000,8500),(13210,15100),(12100,12800)]),
        ("Этюд",0xaa985bff,[]),("Комната",0x798ca6ff,[(0,7800),(8050,16000)]),
        ("Акценты",0x688d85ff,[(810,1550),(4110,4850),(7170,7760),(12100,13350),(13800,14600),(15200,15800)]),
        ("Keys",0x976582ff,[]))):
        route = routes[track]
        route.find("PresentationInfo").set("color", str(color))
        pl = xml.find("Playlists/Playlist[@orig-track-id='%s']" % route.get("id"))
        for j,(start,stop) in enumerate(spans):
            clip = ET.SubElement(pl, "Region", region, id=uid())
            clip.attrib.update({"name":f"{track} · {j+1:02d}", "start":stamp(start),
                "length":stamp(stop-start)+"@"+stamp(start), "whole-file":"0",
                "scale-amplitude": "0.12" if i==3 else "0.32"})
    import sys
    sys.path.insert(0,str(Path(__file__).parent / "music"))
    from make import pattern
    midi = folder / "interchange" / name / "midifiles" / "Keys.mid"
    midi.write_bytes(pattern(False,0))
    mid = uid()
    ET.SubElement(root.find("Sources"),"Source",name=midi.name,type="midi",channel="0",
                  id=mid,flags="Writable,CanRename")
    keys = {"type":"midi","name":"Keys","channels":"1","start":"b0","length":"b7680@b0",
            "source-0":mid,"master-source-0":mid,"opaque":"1","muted":"0"}
    ET.SubElement(root.find("Regions"),"Region",keys,id=uid()).set("whole-file","1")
    playlist = root.find("Playlists/Playlist[@orig-track-id='%s']" % routes["Keys"].get("id"))
    for beat in (0, 12, 24):
        keys["length"]="b7680@b"+str(beat*1920)
        ET.SubElement(playlist,"Region",keys,id=uid()).set("whole-file","0")
    for ms,label in [(2300,"Сцена 1"),(9100,"Дубль"),(13210,"Финал")]:
        ET.SubElement(xml.find("Locations"), "Location", id=uid(), name=label, start=stamp(ms), end=stamp(ms), flags="IsMark", locked="0")
root.set("id-counter", str(counter+1))
xml.write(path, encoding="utf-8", xml_declaration=True)
instant = ET.Element("instant")
ET.SubElement(instant,"LastUsedSnapshot",name=name)
# Show the demo movie as a suggestion. The monitor still waits for a click.
ET.SubElement(instant, "DAWLabMonitor", {"video":"../Studio.mkv" if args.workspace else str(folder / "Studio.mkv"),
              "source":"1", "start-ms":"0", "above":"1", "compact":"0"})
editor = ET.SubElement(instant,"Editor",zoom="680")
ET.SubElement(ET.SubElement(editor,"Selection"),"StripableView",id=routes[roles[0]].get("id"))
ET.ElementTree(instant).write(folder/"instant.xml", encoding="utf-8", xml_declaration=True)
subprocess.run(["ffmpeg","-v","error","-nostdin","-n","-stream_loop","3","-i",str(source/"grid.mp4"),
                "-i",str(captions),"-map","0:v:0","-map","1:s:0","-c","copy","-metadata:s:s:0","language=rus",
                str(folder/"Studio.mkv")],check=True)
if args.workspace:
    for old in folder.glob("*.bak"):
        old.unlink()
    for data in [captions, folder/"Studio.mkv"]:
        target = folder.with_suffix(".roles.ass" if data == captions else data.suffix)
        if target.exists():
            raise SystemExit("Media destination exists")
        data.rename(target)
print(path)
