-- SPDX-License-Identifier: GPL-3.0-or-later
-- Only the isolated session_probe, with the single pinned LGp1 fixture.
local phase = arg[1]
local root = "/profile/test/Dub"
local id = tostring(0x4c477031)
assert(os.getenv("LAB_PROBE") == "sandbox" and (phase == "create" or phase == "reopen"))
if phase == "create" then
    assert(create_session(root, "Dub", 48000))
else
    assert(load_session(root, "Dub"))
end
assert(AudioEngine:running() and AudioEngine:current_backend_name() == "Dummy")
assert(Session:sample_rate() == 48000)
if phase == "create" then
    local route = Session:new_audio_track(2, 2, ARDOUR.RouteGroup(), 1, "Windows",
        ARDOUR.PresentationInfo.max_order, ARDOUR.TrackMode.Normal, true):front()
    local insert = ARDOUR.LuaAPI.new_plugin(Session, id, ARDOUR.PluginType.LXVST, "")
    assert(not insert:isnil(), "no LGp1 Windows VST, expected ID " .. id)
    assert(route:add_processor_by_index(insert, 0, nil, true) == 0)
end
local route = Session:route_by_name("Windows")
assert(not route:isnil())
local fx = route:nth_plugin(0)
assert(not fx:isnil() and route:nth_plugin(1):isnil())
local processor = fx:to_plugininsert()
assert(processor:enabled())
local plugin = processor:plugin(0)
assert(plugin:unique_id() == id and plugin:parameter_is_input(0))
if phase == "create" then
    assert(plugin:get_parameter(0) ~= 0.375)
    assert(ARDOUR.LuaAPI.set_processor_param(fx, 0, 0.375))
    assert(Session:save_state("") == 0)
end
assert(plugin:get_parameter(0) == 0.375, "wrong gain after " .. phase)
local maps = {["/studio/runtime/yabridge/libyabridge-vst2.so"] = false,
              [(os.getenv("DAWLAB_WINDOWS_VST2") or os.getenv("LXVST_PATH")) .. "/Gain.so"] = false}
for line in io.lines("/proc/self/maps") do
    local name = line:match(" r%-xp .-(/.*)$")
    if name and maps[name] ~= nil then maps[name] = true end
end
for file, seen in pairs(maps) do assert(seen, "not mapped: " .. file) end
print("DAWLAB_INSERT|" .. phase .. "|" .. fx:to_stateful():id():to_s() .. "|" ..
      plugin:unique_id() .. "|" .. plugin:get_parameter(0))
collectgarbage()
close_session()
print("DAWLAB_DONE|" .. phase)
