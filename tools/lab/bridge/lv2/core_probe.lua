-- SPDX-License-Identifier: GPL-3.0-or-later
assert(io.open('/case/.d6-dummy', 'r')):close()
assert(load_session('/case/Voice', arg[1]))
assert(AudioEngine:current_backend_name() == 'Dummy')
assert(ARDOUR.LuaAPI.wait_for_process_callback(6, 2000))
local track = Session:route_by_name('Voice FX'):to_track()
assert(not track:isnil())
if arg[2] == 'install' then
    local proc = ARDOUR.LuaAPI.new_plugin(Session, 'D8 ordinary failure', ARDOUR.PluginType.Lua, '')
    assert(proc and not proc:isnil(), 'Missing LuaProc')
    assert(track:add_processor_by_index(proc, 0, nil, true) == 0)
    assert(Session:save_state('') == 0)
    close_session()
    print('D8 installed')
    return
end
assert(not track:nth_plugin(0):isnil())
local region = track:bounce_range(0, tonumber(arg[2]), ARDOUR.InterThreadInfo(),
                                  track:main_outs(), false, 'D8Probe', false)
print('D8 bounce', region and not region:isnil() and 'ok' or 'failed')
close_session()
print('D8 done')
