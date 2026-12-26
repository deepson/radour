-- SPDX-License-Identifier: GPL-3.0-or-later
-- Only the scratch session inside the test mount namespace.
local mode = arg[1]
local api = ARDOUR.LuaAPI
local nodes = tonumber(arg[2]) or 1
local uri = 'urn:dawlab:bridge-gain' .. (nodes > 1 and '-' .. nodes or '')
-- Powers of two give an exact total gain of 0.5 for each supported size.
local gains = nodes == 1 and {0.5} or {0.125, 4, 2, 0.5, 0.25, 4, 0.5, 2}
if mode == 'create' then
    assert(create_session('/case/Voice', 'Voice', 48000))
    for _, name in ipairs({'Voice FX', 'Anchor'}) do
        local track = Session:new_audio_track(2, 2, ARDOUR.RouteGroup(), 1, name,
            ARDOUR.PresentationInfo.max_order, ARDOUR.TrackMode.Normal, true):front()
        assert(track and not track:isnil())
        track:gain_control():set_value(0.5, PBD.GroupControlDisposition.NoGroup)
    end
    Session:master_out():gain_control():set_value(0.5, PBD.GroupControlDisposition.NoGroup)
else
    assert(load_session('/case/Voice', 'Voice'))
end
assert(AudioEngine:current_backend_name() == 'Dummy')
assert(not AudioEngine:freewheeling())
local track = Session:route_by_name('Voice FX')
local anchor = Session:route_by_name('Anchor')
assert(not track:isnil() and not anchor:isnil())
if mode ~= 'create' then
    assert(api.wait_for_process_callback(5, 2000))
    local before = Session:worst_latency_preroll()
    if mode == 'insert' then
        assert(track:signal_latency() == 0)
        track:gain_control():set_value(1, PBD.GroupControlDisposition.NoGroup)
        local proc = api.new_plugin(Session, uri, ARDOUR.PluginType.LV2, '')
        assert(proc and not proc:isnil(), 'LV2 bridge not found')
        assert(track:add_processor_by_index(proc, 0, nil, true) == 0)
        for n = 1, nodes do
            -- nth_parameter counts control ports, including outputs.
            assert(api.set_processor_param(proc, n == 1 and 0 or n + 4, gains[n]))
        end
        assert(api.wait_for_process_callback(5, 2000))
        assert(Session:worst_latency_preroll() == before + 1024)
    end
    local insert = track:nth_plugin(0):to_insert()
    assert(insert:enabled() and insert:get_count() == 2)
    assert(insert:signal_latency() == 1024 and track:signal_latency() == 1024)
    assert(anchor:signal_latency() == 0)
    for i = 0, 1 do
        local plugin = insert:plugin(i)
        for n = 1, nodes do
            assert(plugin:get_parameter(n == 1 and 2 or n + 6) == gains[n])
        end
        assert(plugin:get_parameter(3) == 0)
        assert(plugin:get_parameter(5) == 1024 and plugin:get_parameter(6) == 1)
    end
    print('D6 Dummy', mode, before, Session:worst_latency_preroll(),
          track:signal_latency(), anchor:signal_latency(), insert:get_count())
end
assert(Session:save_state('') == 0)
close_session()
print('D6 saved', mode)
