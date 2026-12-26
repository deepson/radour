-- Run with the saved split layout and the built-in eight-bar desktop project.
local before = daw.session.status()
assert(before.panel == "split" and before.layout.mode == "split")
assert(before.layout.version == 1 and before.layout.regions_left and before.layout.mixer_top)
assert(before.track == 0 and not before.playing)
local selected = daw.region.select({index = 1})
assert(selected.frame == 96000 and selected.selected == 1)
local changed = daw.mixer.fader({delta_db = -3})
assert(changed.fader_db == -3)
for _, panel in ipairs({"editor", "mixer", "sequencer", "piano", "samples", "video", "editor"}) do
    daw.view.show({panel = panel})
    local after = daw.session.status()
    assert(after.panel == panel and after.track == before.track)
    assert(after.selected == selected.selected and after.frame == selected.frame)
    assert(after.fader_db == changed.fader_db and not after.playing)
    for k, v in pairs(before.layout) do
        assert(after.layout[k] == v)
    end
end
assert(daw.edit.undo().fader_db == before.fader_db)
return {workspace_ok = true, layout = before.layout}
