-- SPDX-License-Identifier: GPL-3.0-or-later
-- Only the synthetic Voice session mounted in the private test namespace.
local mode = arg[1]
local api = ARDOUR.LuaAPI
assert(mode == 'insert' or mode == 'reopen')
assert(load_session('/case/Voice', 'Voice'))
assert(AudioEngine:current_backend_name() == 'Dummy')
assert(api.wait_for_process_callback(5, 2000))
local track = Session:route_by_name('Voice FX')
local anchor = Session:route_by_name('Anchor')
local before = Session:worst_latency_preroll()
local controls = {0.125, 3.5, 22.5}
if mode == 'insert' then
    assert(track:signal_latency() == 0)
    local proc = api.new_plugin(Session, 'urn:dawlab:isolated-peak-compressor', ARDOUR.PluginType.LV2, '')
    assert(proc and not proc:isnil())
    assert(track:add_processor_by_index(proc, 0, nil, true) == 0)
    track:gain_control():set_value(1, PBD.GroupControlDisposition.NoGroup)
    for n, value in ipairs(controls) do
        assert(api.set_processor_param(proc, n - 1, value))
    end
    assert(api.wait_for_process_callback(5, 2000))
end
local insert = track:nth_plugin(0):to_insert()
local after = Session:worst_latency_preroll()
print('D6 compressor', mode, before, after, track:signal_latency(), anchor:signal_latency(), insert:get_count())
assert(insert:enabled() and insert:get_count() == 2)
assert(insert:signal_latency() == 1020 and track:signal_latency() == 1020)
assert(anchor:signal_latency() == 0 and not AudioEngine:freewheeling())
assert(after == before + (mode == 'insert' and 1020 or 0))
for i = 0, 1 do
    local plugin = insert:plugin(i)
    for n, value in ipairs(controls) do
        assert(plugin:get_parameter(n + 1) == value)
    end
    assert(plugin:get_parameter(5) == 0 and plugin:get_parameter(7) == 1020)
    assert(plugin:get_parameter(8) == 1)
end
assert(Session:save_state('') == 0)
close_session()
print('D6 saved', mode)
