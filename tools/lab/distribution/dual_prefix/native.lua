-- SPDX-License-Identifier: GPL-3.0-or-later
-- Native control for the two VST2 IDs used in dual_session.py.
local phase = arg[1]
local root = "/profile/test/Dual"
assert(os.getenv("LAB_IDENTITY") == "sandbox" and not os.getenv("WINEPREFIX"))
assert(not os.getenv("WINELOADER") and not os.getenv("DISPLAY"))
local entries = {{"Gain", tostring(0x4c477031), 0.375, arg[2]},
                 {"Alternate", tostring(0x4c477032), 0.625, arg[3]}}
if phase == "create" then
    assert(create_session(root, "Dual", 48000))
else
    assert(phase == "reopen" and load_session(root, "Dual"))
end
assert(AudioEngine:running() and AudioEngine:current_backend_name() == "Dummy")
assert(Session:sample_rate() == 48000)
if phase == "create" then
    for _, row in ipairs(entries) do
        local route = Session:new_audio_track(2, 2, ARDOUR.RouteGroup(), 1, row[1],
            ARDOUR.PresentationInfo.max_order, ARDOUR.TrackMode.Normal, true):front()
        local fx = ARDOUR.LuaAPI.new_plugin(Session, row[2], ARDOUR.PluginType.LXVST, "")
        assert(not fx:isnil() and route:add_processor_by_index(fx, 0, nil, true) == 0)
        assert(ARDOUR.LuaAPI.set_processor_param(route:nth_plugin(0), 0, row[3]))
    end
    assert(Session:save_state("") == 0)
end
local seen = {}
for line in io.lines("/proc/self/maps") do
    local path = line:match(" r%-xp .-(/.*)$")
    if path then seen[path] = true end
end
for _, row in ipairs(entries) do
    local route = Session:route_by_name(row[1])
    assert(not route:isnil() and route:nth_plugin(1):isnil())
    local fx = route:nth_plugin(0)
    assert(not fx:isnil() and fx:to_plugininsert():enabled())
    local plugin = fx:to_plugininsert():plugin(0)
    assert(plugin:unique_id() == row[2] and plugin:get_parameter(0) == row[3])
    assert(seen[row[4]], "missing mapped fixture " .. row[4])
    print("PAIR_INSERT|" .. row[1] .. "|" .. fx:to_stateful():id():to_s() .. "|" .. row[2] .. "|" .. row[3])
end
collectgarbage()
close_session()
print("PAIR_OK|" .. phase)
