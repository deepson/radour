-- SPDX-License-Identifier: GPL-3.0-or-later
-- Run only through test_lv2_in_studio.py, in a disposable mount namespace.
local phase = arg[1]
local writing = phase == "create" or phase == "edit"
local session_dir = "/work/Probe"
assert(writing or phase == "check" or phase == "masked")
if phase == "create" then
    assert(create_session(session_dir, "Probe", 48000))
else
    assert(load_session(session_dir, "Probe"))
end
assert(AudioEngine:running())
assert(AudioEngine:current_backend_name() == "Dummy", AudioEngine:current_backend_name())
assert(Session:sample_rate() == 48000)

local function verify(name, uri, channels, ordinal, port, first, second)
    if phase == "create" then
        local route = Session:new_audio_track(channels, channels, ARDOUR.RouteGroup(), 1,
            name, ARDOUR.PresentationInfo.max_order, ARDOUR.TrackMode.Normal, true):front()
        local processor = ARDOUR.LuaAPI.new_plugin(Session, uri, ARDOUR.PluginType.LV2, "")
        assert(not processor:isnil(), "cannot instantiate " .. uri)
        assert(route:add_processor_by_index(processor, 0, nil, true) == 0, uri)
    end
    local route = Session:route_by_name(name)
    assert(not route:isnil(), name)
    local processor = route:nth_plugin(0)
    if phase == "masked" and name == "Calf" then
        assert(processor:isnil(), "found Calf despite masking bundle")
        print("ABSENT|" .. uri)
        return
    end
    assert(not processor:isnil(), "missing insert " .. uri)
    assert(route:nth_plugin(1):isnil(), "extra insert " .. name)
    local insert = processor:to_plugininsert()
    assert(not insert:isnil() and insert:enabled(), uri)
    local plugin = insert:plugin(0)
    assert(not plugin:isnil() and plugin:unique_id() == uri, uri)
    assert(plugin:get_info().unique_id == uri, uri)
    assert(plugin:nth_parameter(ordinal, false) == port and plugin:parameter_is_input(port), uri)
    local before = plugin:get_parameter(port)
    if phase == "create" then
        assert(before ~= first and before ~= second, "default collides with fixture " .. uri)
    else
        local expected = phase == "edit" and first or second
        assert(before == expected, uri .. " restored " .. before .. ", expected " .. expected)
    end
    if writing then
        local target = phase == "create" and first or second
        assert(ARDOUR.LuaAPI.set_processor_param(processor, ordinal, target), uri)
        assert(plugin:get_parameter(port) == target, "parameter did not change " .. uri)
    end
    print(table.concat({"INSTANCE", name, route:to_stateful():id():to_s(),
        processor:to_stateful():id():to_s(),
        plugin:unique_id(), before, plugin:get_parameter(port)}, "|"))
end

for i = 2, #arg, 7 do
    verify(arg[i], arg[i+1], tonumber(arg[i+2]), tonumber(arg[i+3]), tonumber(arg[i+4]),
        tonumber(arg[i+5]), tonumber(arg[i+6]))
end

-- A scan alone, or a retained UnknownProcessor, cannot prove where DSP came from.
for line in io.lines("/proc/self/maps") do
    local path = line:match(" r%-xp .-(/.*)$")
    if path then print("MAP|" .. path) end
end
if writing then assert(Session:save_state("") == 0) end
collectgarbage()
close_session()
print("COMPLETE|" .. phase)
