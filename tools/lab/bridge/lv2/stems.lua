-- SPDX-License-Identifier: GPL-3.0-or-later
assert(io.open('/case/.d10-dummy', 'r')):close()
assert(create_session('/case/Parts', 'Parts', 48000))
assert(AudioEngine:current_backend_name() == 'Dummy')
for _, name in ipairs({'Voice A', 'Voice B', 'Music'}) do
    local channels = name == 'Music' and 2 or 1
    local track = Session:new_audio_track(channels, channels, ARDOUR.RouteGroup(), 1, name,
        ARDOUR.PresentationInfo.max_order, ARDOUR.TrackMode.Normal, true):front()
    assert(track and not track:isnil())
    track:gain_control():set_value(name == 'Voice A' and 1 or 0.5, PBD.GroupControlDisposition.NoGroup)
end
Session:master_out():gain_control():set_value(0.5, PBD.GroupControlDisposition.NoGroup)
assert(ARDOUR.LuaAPI.wait_for_process_callback(6, 2000))
assert(Session:save_state('') == 0)
close_session()
print('D10 created')
