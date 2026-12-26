-- SPDX-License-Identifier: GPL-3.0-or-later
-- test_lv2_audio.py runs each invocation in a fresh bubblewrap namespace.
local phase, frames, preset = arg[1], tonumber(arg[2]), arg[3]
local folder, voice = "/work/Voice", "Голос"
local probes = {}
for i = 4, #arg, 5 do
    probes[#probes + 1] = {name=arg[i], uri=arg[i+1], ordinal=tonumber(arg[i+2]),
                          port=tonumber(arg[i+3]), gain=tonumber(arg[i+4])}
end

local function export(name)
    local job = Session:simple_export()
    assert(job:set_preset(preset), "missing float export preset")
    job:set_name(name)
    job:set_folder("/work/exports")
    job:set_range(0, frames)
    assert(job:run_export(), "failed export " .. name)
    print("EXPORT|" .. name)
end

local function process()
    if phase == "seed" then
        assert(create_session(folder, "Voice", 48000))
    else
        assert(load_session(folder, phase == "render" and "Voice" or phase))
    end
    assert(AudioEngine:running() and AudioEngine:current_backend_name() == "Dummy")
    assert(Session:sample_rate() == 48000)
    if phase == "seed" then
        Session:new_audio_track(2, 2, ARDOUR.RouteGroup(), 1, voice,
            ARDOUR.PresentationInfo.max_order, ARDOUR.TrackMode.Normal, true)
        assert(Session:save_state("") == 0)
        return
    end

    local route = Session:route_by_name(voice)
    assert(not route:isnil(), voice)
    if phase == "render" then
        assert(route:nth_plugin(0):isnil())
        export("dry")
        for i, p in ipairs(probes) do
            local proc = ARDOUR.LuaAPI.new_plugin(Session, p.uri, ARDOUR.PluginType.LV2, "")
            assert(not proc:isnil(), p.uri)
            assert(route:add_processor_by_index(proc, i-1, nil, true) == 0, p.uri)
            assert(ARDOUR.LuaAPI.set_processor_param(proc, p.ordinal, p.gain), p.uri)
        end
    end

    local function verify(which)
        for i, p in ipairs(probes) do
            local processor = route:nth_plugin(i-1)
            assert(not processor:isnil(), p.uri)
            local insert = processor:to_plugininsert()
            local active = which == p.name
            -- Never repair state on reload. Ardour may use LV2 enabled or host bypass.
            if phase == "render" then insert:enable(active) end
            assert(insert:enabled() == active, "snapshot " .. which .. " has wrong bypass for " .. p.uri)
            assert(insert:get_count() >= 1)
            for n = 0, insert:get_count() - 1 do
                local plugin = insert:plugin(n)
                assert(plugin:unique_id() == p.uri, p.uri)
                assert(plugin:nth_parameter(p.ordinal, false) == p.port, p.uri)
                assert(plugin:get_parameter(p.port) == p.gain, "wrong gain " .. p.uri)
            end
        end
        assert(route:nth_plugin(#probes):isnil())
    end

    if phase == "render" then
        local snapshots = {}
        for _, p in ipairs(probes) do snapshots[#snapshots+1] = p.name end
        snapshots[#snapshots+1] = "bypass"
        for _, name in ipairs(snapshots) do
            verify(name)
            assert(Session:save_state(name) == 0)
            export(name)
            collectgarbage()
        end
    else
        verify(phase)
        export(phase .. "-reload")
    end
    for line in io.lines("/proc/self/maps") do
        local path = line:match(" r%-xp .-(/.*)$")
        if path then print("MAP|" .. path) end
    end
end

process()
collectgarbage()
close_session()
print("COMPLETE|" .. phase)
