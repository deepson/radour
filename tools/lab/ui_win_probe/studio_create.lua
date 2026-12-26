-- SPDX-License-Identifier: GPL-3.0-or-later
local root = "/profile/test/Test"
local id, kind, tag = tostring(0x4c436b31), ARDOUR.PluginType.LXVST, "LCk1"
if arg[2] then
    assert(arg[2] == "71AC5A39327F48C19FE48E105BC2C501")
    id, kind, tag = arg[2], ARDOUR.PluginType.VST3, "ClickProbe3"
end
assert(os.getenv("LAB_CLICK_XVFB") == "studio" and os.getenv("WINEPREFIX") == "/profile/wine")
if arg[1] == "create" then
    assert(create_session(root, "Test", 48000))
    local route = Session:new_audio_track(2, 2, ARDOUR.RouteGroup(), 1, "Windows",
        ARDOUR.PresentationInfo.max_order, ARDOUR.TrackMode.Normal, true):front()
    local insert = ARDOUR.LuaAPI.new_plugin(Session, id, kind, "")
    assert(not insert:isnil(), "missing " .. tag)
    assert(route:add_processor_by_index(insert, 0, nil, true) == 0)
    assert(Session:save_state("") == 0)
else
    assert(arg[1] == "verify" and load_session(root, "Test"))
end
assert(AudioEngine:running() and AudioEngine:current_backend_name() == "Dummy")
assert(Session:sample_rate() == 48000)
local route = Session:route_by_name("Windows")
assert(not route:isnil() and route:nth_plugin(1):isnil())
local fx = route:nth_plugin(0)
assert(not fx:isnil() and fx:to_plugininsert():enabled())
local plugin = fx:to_plugininsert():plugin(0)
local gain = plugin:get_parameter(0)
assert(plugin:unique_id() == id and gain == (arg[1] == "create" and 1 or 0.75))
print("LUA " .. tag .. " " .. arg[1] .. " " .. fx:to_stateful():id():to_s() .. " " .. gain)
collectgarbage()
close_session()
