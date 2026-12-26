-- SPDX-License-Identifier: GPL-3.0-or-later
local m = daw.music.snapshot({})
local drums
for _, c in ipairs(m.clips) do
    if c.octet then drums = c.id end
end
assert(drums)
daw.music.tempo({bpm=110})
for i=0,31 do
    daw.music.add({clip=drums,tick=i*1920,key=36,channel=9,length=360,velocity=98})
end
local n = daw.music.snapshot({})
for _, c in ipairs(n.clips) do
    if c.id == drums then assert(#c.notes == 32) end
end
daw.session.save({})
return daw.music.snapshot({}).bpm
