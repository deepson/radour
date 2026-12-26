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
-- Only run in make.py's disposable CLI profile. AutoConnect can still be
-- writing the output ports when new_midi_track returns. Never disconnect
-- those ports while that worker owns them. Build the exact graph once.
local function pair(src, offset, dst)
    for ch=0,1 do
        local port = src:output():audio(offset+ch)
        local target = dst:input():audio(ch):name()
        assert(port:connect(target)==0, target)
        assert(port:connected_to(target), target)
    end
end

local function prepare()
    local master = Session:master_out()
    local keys = instrument("Keys","https://community.ardour.org/node/7596",2)
    local t = instrument("Octet","urn:dawlab:octet",16)
    t:panner_shell():set_bypassed(true)
    pair(keys, 0, master)
    for i,name in ipairs({"Kick","Snare","Closed","Open","Low","Mid","Clap","Crash"}) do
        Session:new_audio_route(2,2,ARDOUR.RouteGroup(),1,name,ARDOUR.PresentationInfo.Flag.AudioBus,order)
        local bus = Session:route_by_name(name)
        assert(not bus:isnil(), name)
        pair(t, (i-1)*2, bus)
        pair(bus, 0, master)
    end
    assert(Session:save_state('')==0)
end

local config = ARDOUR.config()
local input, output = config:get_input_auto_connect(), config:get_output_auto_connect()
config:set_input_auto_connect(ARDOUR.AutoConnectOption.ManualConnect)
config:set_output_auto_connect(ARDOUR.AutoConnectOption.ManualConnect)
local ok, err = pcall(prepare)
close_session()
config:set_input_auto_connect(input)
config:set_output_auto_connect(output)
assert(ok, err)
