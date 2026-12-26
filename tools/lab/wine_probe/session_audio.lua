-- SPDX-License-Identifier: GPL-3.0-or-later
-- Only the LGp1 session in the session_audio.py namespace.
local phase, frames, preset = arg[1], tonumber(arg[2]), arg[3]
local id, root = tostring(0x4c477031), "/profile/test/Dub"
assert(os.getenv("LAB_PROBE") == "sandbox" and frames == 96037)
local function exercise()
    if phase == "seed" then
        assert(create_session(root, "Dub", 48000))
    else
        assert(phase == "create" or phase == "reopen" or phase == "bypass")
        assert(load_session(root, phase == "bypass" and "Bypass" or "Dub"))
    end
    assert(AudioEngine:running() and AudioEngine:current_backend_name() == "Dummy")
    assert(Session:sample_rate() == 48000)
    if phase == "seed" then
        Session:new_audio_track(2, 2, ARDOUR.RouteGroup(), 1, "Anna",
            ARDOUR.PresentationInfo.max_order, ARDOUR.TrackMode.Normal, true)
        assert(Session:save_state("") == 0)
        return
    end

    local route = Session:route_by_name("Anna")
    assert(not route:isnil())
    if phase == "create" then
        assert(route:nth_plugin(0):isnil())
        local insert = ARDOUR.LuaAPI.new_plugin(Session, id, ARDOUR.PluginType.LXVST, "")
        assert(not insert:isnil(), "missing LGp1 descriptor")
        assert(route:add_processor_by_index(insert, 0, nil, true) == 0)
    end
    local fx = route:nth_plugin(0)
    assert(not fx:isnil() and route:nth_plugin(1):isnil())
    local insert = fx:to_plugininsert()
    assert(insert:get_count() == 1 and insert:enabled() == (phase ~= "bypass"))
    local plugin = insert:plugin(0)
    assert(plugin:unique_id() == id and plugin:parameter_is_input(0))
    if phase == "create" then
        assert(plugin:get_parameter(0) == 1)
        assert(ARDOUR.LuaAPI.set_processor_param(fx, 0, 0.375))
    end
    assert(plugin:get_parameter(0) == 0.375, "wrong gain after " .. phase)
    assert(insert:signal_latency() == 0, "nonzero reported latency")
    print("DAWLAB_LATENCY|" .. phase .. "|" .. string.format("%d", insert:signal_latency()))
    print("DAWLAB_INSERT|" .. phase .. "|" .. fx:to_stateful():id():to_s() .. "|" ..
          plugin:unique_id() .. "|" .. plugin:get_parameter(0))
    if phase == "create" then
        -- Capture a live render before persisting either snapshot.
        local job = Session:simple_export()
        assert(job:set_preset(preset))
        job:set_name("live")
        job:set_folder("/profile/test")
        job:set_range(0, frames)
        assert(job:run_export())
        assert(Session:save_state("") == 0)
        insert:enable(false)
        assert(not insert:enabled() and Session:save_state("Bypass") == 0)
    end
end

exercise()
collectgarbage()
close_session()
print("DAWLAB_DONE|" .. phase)
