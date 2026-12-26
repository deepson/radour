-- SPDX-License-Identifier: GPL-3.0-or-later
assert(load_session(arg[1],arg[2]))
local order = ARDOUR.PresentationInfo.max_order
local function instrument(name,uri,channels)
    local p = ARDOUR.LuaAPI.new_plugin_info(uri,ARDOUR.PluginType.LV2)
    assert(not p:isnil(),uri)
    local t = Session:new_midi_track(ARDOUR.ChanCount(ARDOUR.DataType("midi"),1),
        ARDOUR.ChanCount(ARDOUR.DataType("audio"),channels),false,p,nil,ARDOUR.RouteGroup(),
        1,name,order,ARDOUR.TrackMode.Normal,true):front()
    assert(not t:isnil(),name)
    return t
end
instrument("Keys","https://community.ardour.org/node/7596",2)
local t = instrument("Octet","urn:dawlab:octet",16)
t:output():disconnect_all(nil)
t:panner_shell():set_bypassed(true)
for i,name in ipairs({"Kick","Snare","Closed","Open","Low","Mid","Clap","Crash"}) do
    Session:new_audio_route(2,2,ARDOUR.RouteGroup(),1,name,ARDOUR.PresentationInfo.Flag.AudioBus,order)
    local bus = Session:route_by_name(name)
    for ch=0,1 do
        t:output():audio((i-1)*2+ch):connect(bus:input():audio(ch):name())
    end
end
assert(Session:save_state('')==0)
close_session()
