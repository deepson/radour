-- SPDX-License-Identifier: GPL-3.0-or-later
-- Test-only mono feeds. No hardware ports and no connection to the Master.
local function add()
    local manual = ARDOUR.AutoConnectOption.ManualConnect
    ARDOUR.config():set_input_auto_connect(manual)
    ARDOUR.config():set_output_auto_connect(manual)
    assert(load_session("/test/Studio", "Studio"))
    assert(AudioEngine:current_backend_name() == "Dummy")
    for i, role in ipairs({"Ника", "Ян"}) do
        local track = Session:new_audio_track(1, 1, ARDOUR.RouteGroup(), 1, "Feed" .. i,
            ARDOUR.PresentationInfo.max_order, ARDOUR.TrackMode.Normal, false):front()
        assert(Session:wait_for_auto_connect(5000))
        local target = Session:route_by_name(role):input():audio(0)
        assert(track:output():audio(0):connect(target:name()) == 0)
    end
    for route in Session:get_routes():iter() do
        assert(not route:input():physically_connected() and not route:output():physically_connected())
    end
    assert(Session:save_state("") == 0)
end

add()
collectgarbage()
close_session()
print("READY")
