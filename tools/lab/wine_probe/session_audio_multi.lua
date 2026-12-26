-- SPDX-License-Identifier: GPL-3.0-or-later
-- Two independent automatable LGp1 inserts in a private Dummy session.
local phase, frames, preset = arg[1], tonumber(arg[2]), arg[3]
local id, root = tostring(0x4c477031), "/profile/test/Dub"
local tracks = {{"Anna", 0.25, 0.75}, {"Boris", 0.5, 0.125}}
assert(os.getenv("LAB_PROBE") == "sandbox" and os.getenv("AUDIO_PROBE_GROUP") and frames == 96037)

local function prepare(spec)
    local route = Session:route_by_name(spec[1])
    assert(not route:isnil())
    if phase == "create" then
        assert(route:nth_plugin(0):isnil())
        local fx = ARDOUR.LuaAPI.new_plugin(Session, id, ARDOUR.PluginType.LXVST, "")
        assert(not fx:isnil() and route:add_processor_by_index(fx, 0, nil, true) == 0)
    end
    local fx = route:nth_plugin(0)
    assert(not fx:isnil() and route:nth_plugin(1):isnil())
    local insert = fx:to_plugininsert()
    assert(insert:get_count() == 1 and insert:enabled() == (phase ~= "bypass"))
    local plugin = insert:plugin(0)
    assert(plugin:unique_id() == id and plugin:parameter_is_input(0))
    local param = Evoral.Parameter(ARDOUR.AutomationType.PluginAutomation, 0, 0)
    local control = fx:to_automatable():automation_control(param, false)
    local al, cl = ARDOUR.LuaAPI.plugin_automation(fx, 0)
    assert(not control:isnil() and not al:isnil() and not cl:isnil())
    local points = {{0, spec[2]}, {40000, spec[2]}, {52000, spec[3]}, {frames, spec[3]}}
    if phase == "create" then
        assert(plugin:get_parameter(0) == 1)
        assert(ARDOUR.LuaAPI.set_processor_param(fx, 0, spec[2]))
        assert(plugin:get_parameter(0) == spec[2])
        cl:clear_list()
        for _, p in ipairs(points) do cl:add(Temporal.timepos_t(p[1]), p[2], false, false) end
        control:set_automation_state(ARDOUR.AutoState.Play)
    end
    -- Never write to the control or repair the automation on reload.
    assert(control:automation_state() == ARDOUR.AutoState.Play)
    assert(cl:size() == #points)
    for _, p in ipairs(points) do assert(cl:eval(Temporal.timepos_t(p[1])) == p[2]) end
    assert(insert:signal_latency() == 0)
    print("DUO_INSERT|" .. phase .. "|" .. spec[1] .. "|" .. fx:to_stateful():id():to_s() .. "|" ..
          plugin:unique_id() .. "|" .. cl:eval(Temporal.timepos_t(0)) .. "|" .. cl:eval(Temporal.timepos_t(frames)))
    return insert
end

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
        for _, spec in ipairs(tracks) do
            Session:new_audio_track(2, 2, ARDOUR.RouteGroup(), 1, spec[1],
                ARDOUR.PresentationInfo.max_order, ARDOUR.TrackMode.Normal, true)
        end
        assert(Session:save_state("") == 0)
        return
    end
    local inserts = {}
    for _, spec in ipairs(tracks) do inserts[#inserts + 1] = prepare(spec) end
    -- Both instances stay alive until the supervisor takes its process snapshot.
    local ready = assert(io.open("/profile/test/ready-" .. phase, "w"))
    ready:write("ready\n")
    ready:close()
    assert(io.read("*l") == "captured")
    if phase == "create" then
        local job = Session:simple_export()
        assert(job:set_preset(preset))
        job:set_name("live")
        job:set_folder("/profile/test")
        job:set_range(0, frames)
        assert(job:run_export())
        assert(Session:save_state("") == 0)
        for _, insert in ipairs(inserts) do
            insert:enable(false)
            assert(not insert:enabled())
        end
        assert(Session:save_state("Bypass") == 0)
    end
end

exercise()
collectgarbage()
close_session()
print("DAWLAB_DONE|" .. phase)
