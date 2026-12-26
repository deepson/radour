-- SPDX-License-Identifier: GPL-3.0-or-later
-- Interactive practice on the bundled 48 kHz Studio copy. No recording or playback.
local first, second
for _,r in ipairs(daw.session.regions({})) do
    if r.start==110400 and r.length==52800 then
        local c=daw.clip.snapshot({region=r.id})
        if c.name=="Ника · 01" then first=c end
    end
end
assert(first and not first.locked, "Ожидается учебная сессия Studio")
for _,r in ipairs(daw.session.regions({})) do
    if r.track==first.track and r.start>first.start and (not second or r.start<second.start) then
        second=r
    end
end
assert(second and second.length>48000)
local track=first.track
daw.clip.copy({region=first.region,at=72000})
local intro
for _,r in ipairs(daw.session.regions({})) do
    if r.track==track and r.start==72000 then intro=r.id end
end
assert(intro)
daw.clip.fade({region=intro,edge="in",length=12000,shape="slow"})
daw.clip.fade({region=intro,edge="out",length=14400,shape="power"})
daw.clip.fade({region=first.region,edge="out",length=8700,shape="symmetric"})
daw.clip.range({region=first.region,start=128000,["end"]=151000,db=4,ramp_ms=42})
daw.clip.fade({region=second.id,edge="in",length=23040,shape="linear"})
daw.clip.point({region=second.id,from=31000,at=31000,gain=1.2})
daw.clip.point({region=second.id,from=43600,at=43600,gain=0.55})
daw.automation.range({track=track,start=144000,["end"]=second.start+24000,db=-3,ramp_ms=80})
daw.transport.seek({frame=139200})
daw.workspace.show({page="editor"})
daw.workspace.select({route=track})
daw.workspace.lane({route=track,height=256,narrow=false,visible=true})
daw.workspace.waveform({gain=4,log=false,rms=true,zoom_power=2})
daw.session.save({})
assert(daw.automation.snapshot({track=track}).enabled)
assert(daw.clip.snapshot({region=first.region}).enabled)
return daw.session.status({}).frame
