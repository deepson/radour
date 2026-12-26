-- SPDX-License-Identifier: GPL-3.0-or-later
-- Only the new /case/Voice session in the private mount namespace.
assert(io.open('/case/.d6-dummy', 'r')):close()
local mode, snapshot, kind = arg[1], arg[2], arg[3]
local isolated = kind == 'isolated' or kind == 'missing'
local api = ARDOUR.LuaAPI
local function wait(n)
    assert(api.wait_for_process_callback(n, 2000))
end
if mode == 'create' then
    assert(create_session('/case/Voice', 'Voice', 48000))
    for _, name in ipairs({'Voice FX', 'Anchor'}) do
        local track = Session:new_audio_track(2, 2, ARDOUR.RouteGroup(), 1, name,
            ARDOUR.PresentationInfo.max_order, ARDOUR.TrackMode.Normal, true):front()
        assert(track and not track:isnil())
        track:gain_control():set_value(name == 'Anchor' and 0.5 or 1, PBD.GroupControlDisposition.NoGroup)
    end
    Session:master_out():gain_control():set_value(0.5, PBD.GroupControlDisposition.NoGroup)
else
    assert(load_session('/case/Voice', snapshot))
end
assert(AudioEngine:current_backend_name() == 'Dummy')
assert(not AudioEngine:freewheeling())
local track = Session:route_by_name('Voice FX')
local anchor = Session:route_by_name('Anchor')
assert(not track:isnil() and not anchor:isnil())
wait(6)
local before = Session:worst_latency_preroll()
assert(Session:get_block_size() == 1024)
local base = 1056 -- candidate-40 Dummy without plugin
assert(before == base + ((isolated and mode ~= 'insert') and 2048 or 0))
if mode ~= 'create' then
    if mode == 'insert' then
        assert(track:signal_latency() == 0)
        local uri = isolated and 'urn:dawlab:ace-isolated-stereo' or 'urn:ardour:a-comp#stereo'
        local proc = api.new_plugin(Session, uri, ARDOUR.PluginType.LV2, '')
        assert(proc and not proc:isnil(), 'LV2 not found')
        assert(track:add_processor_by_index(proc, 0, nil, true) == 0)
    end
    local proc = track:nth_plugin(0)
    local insert = proc:to_insert()
    assert(insert:get_count() == 1)
    local plugin = insert:plugin(0)
    local function get(n) return plugin:get_parameter(n) end
    local function set(values)
        for i, v in ipairs(values) do assert(api.set_processor_param(proc, i - 1, v)) end
        wait(6)
    end
    local a = {8.5, 195, 1.5, 4.5, -21.75, 0}
    local b = {2, 60, 2, 9, -32, 0}
    local function verify(values, enabled)
        for i, v in ipairs(values) do assert(get(i - 1) == v, 'Control '..i) end
        assert(get(9) == 0)
        assert(insert:enabled() == enabled and get(10) == (enabled and 1 or 0))
        local latency = isolated and 2048 or 0
        print('D6 report', mode, kind, Session:get_block_size(), before, Session:worst_latency_preroll(),
              track:signal_latency(), insert:signal_latency(), anchor:signal_latency(), get(10))
        if isolated then
            print('D6 worker', get(16), get(17), get(18), get(19), get(20))
            assert(get(16) == 0 and get(17) == 0 and get(18) == latency)
            if mode == 'missing' then
                assert(get(19) == 5 and get(20) > 0)
            else
                assert(get(19) == 1)
            end
        end
        assert(track:signal_latency() == latency and insert:signal_latency() == latency)
        assert(anchor:signal_latency() == 0)
        assert(Session:worst_latency_preroll() == before + (mode == 'insert' and latency or 0))
    end
    if mode == 'insert' then
        set(a)
        verify(a, true)
    elseif mode == 'bypass' then
        verify(a, true)
        insert:enable(false)
        wait(6)
        verify(a, false)
    elseif mode == 'edit' then
        verify(a, false)
        set(b)
        insert:enable(true)
        wait(6)
        verify(b, true)
    elseif mode == 'missing' then
        verify(b, true)
    elseif mode == 'crash' then
        verify(b, true)
        local origin = ARDOUR.TransportRequestSource.TRS_UI
        local function live(block, count)
            assert(Session:get_block_size() == block)
            local initial = get(20)
            Session:request_roll(origin)
            wait(count)
            local misses = get(20) - initial
            print('D6 live', block, Session:transport_sample(), get(6), get(19), misses)
            assert(Session:transport_rolling() and get(19) == 1 and get(6) > 1)
            assert(misses == 0, 'Live dry fallback')
        end
        -- Record only internal Master L/R. Disconnect the new output before
        -- attaching the inputs so there is no return path into Master.
        local capture = Session:new_audio_track(2, 2, ARDOUR.RouteGroup(), 1, 'Print',
            ARDOUR.PresentationInfo.max_order, ARDOUR.TrackMode.Normal, true):front()
        assert(capture and not capture:isnil())
        capture:output():disconnect_all()
        capture:input():disconnect_all()
        assert(not capture:output():audio(0):connected() and not capture:output():audio(1):connected())
        for i = 0, 1 do
            local source = Session:master_out():output():audio(i)
            assert(source:connect(capture:input():audio(i):name()) == 0)
        end
        wait(8)
        capture:rec_enable_control():set_value(1, PBD.GroupControlDisposition.NoGroup)
        wait(5)
        Session:maybe_enable_record(false)
        live(1024, 22)
        assert(Session:actively_recording())
        local start, misses = Session:transport_sample(), get(20)
        assert(Session:transport_rolling() and start > 0 and get(6) > 1)
        assert(io.open('/case/rolling', 'w')):close()
        for i = 1, 25 do
            if get(19) == 2 then break end
            wait(2)
        end
        wait(10)
        print('D6 after kill', Session:transport_sample(), get(6), get(19), get(20))
        assert(Session:transport_rolling() and Session:transport_sample() > start)
        assert(get(19) == 2 and get(20) > misses and get(6) == 0)
        assert(get(18) == 2048 and track:signal_latency() == 2048)
        assert(Session:worst_latency_preroll() == before)
        -- nth control 12 is raw LV2 port 17 (five audio ports).
        assert(api.set_processor_param(proc, 12, 1))
        wait(8)
        assert(api.set_processor_param(proc, 12, 0))
        wait(14)
        print('D6 restart', Session:transport_sample(), get(6), get(19), get(20))
        assert(Session:transport_rolling() and Session:actively_recording() and get(6) > 1)
        verify(b, true)
        Session:request_stop(false, false, origin)
        wait(10)
        assert(not Session:transport_rolling())
        Session:disable_record(false, true)
        capture:rec_enable_control():set_value(0, PBD.GroupControlDisposition.NoGroup)
        wait(8)
        assert(AudioEngine:set_buffer_size(128) == 0)
        wait(25)
        live(128, 80)
        verify(b, true)
        Session:request_stop(false, false, origin)
        wait(10)
    else
        error('Unexpected mode')
    end
end
assert(Session:save_state('') == 0)
close_session()
print('D6 saved', mode, snapshot)
