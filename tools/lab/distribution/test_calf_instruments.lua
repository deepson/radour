-- SPDX-License-Identifier: GPL-3.0-or-later
assert(os.getenv("DAWLAB_CALF_TEST") == "1" and arg[1] and arg[2] and
       os.getenv("HOME") == "/tmp/home", "requires disposable bwrap")
local create = arg[1] == "create"
local uri = "http://calf.sourceforge.net/plugins/Fluidsynth"
if create then
    assert(create_session("/work/Calf", "Calf", 48000))
    local info = ARDOUR.LuaAPI.new_plugin_info(uri, ARDOUR.PluginType.LV2)
    assert(not info:isnil())
    Session:new_midi_track(ARDOUR.ChanCount(ARDOUR.DataType("midi"), 1),
        ARDOUR.ChanCount(ARDOUR.DataType("audio"), 2), false, info, nil, ARDOUR.RouteGroup(),
        1, "Instrument", ARDOUR.PresentationInfo.max_order, ARDOUR.TrackMode.Normal, true)
else
    assert(load_session("/work/Calf", "Calf"))
end
assert(Session:sample_rate() == 48000)
assert(AudioEngine:running() and AudioEngine:current_backend_name() == "Dummy")
local function run()
    local route = Session:route_by_name("Instrument")
    assert(not route:isnil())
    local insert = route:nth_plugin(0):to_plugininsert()
    assert(not insert:isnil() and insert:enabled())
    local plugin = insert:plugin(0)
    assert(plugin:unique_id() == uri)
    if create then
        local ps = plugin:preset_by_label("ProbeHum")
        assert(ps and ps.valid, "missing preset")
        assert(plugin:load_preset(ps), "load preset")
        assert(ARDOUR.LuaAPI.set_plugin_insert_param(insert, 0, 0.25))
        assert(ARDOUR.LuaAPI.set_plugin_insert_param(insert, 2, 0))
        assert(ARDOUR.LuaAPI.set_plugin_insert_param(insert, 3, 0))
    end
    assert(plugin:get_parameter(2) == 0.25 and plugin:get_parameter(4) == 0 and
           plugin:get_parameter(5) == 0, "gain or effects not restored")
    local mapped = {}
    for line in io.lines("/proc/self/maps") do
        local path = line:match(" r%-xp .-(/.*)$")
        if path then mapped[path] = true end
    end
    local engine = false
    for path in pairs(mapped) do
        if path:find("/libardour.so", 1, true) then
            assert(path:find(arg[2] .. "/lib/ardour9/libardour.so", 1, true) == 1)
            engine = true
        end
    end
    assert(engine, "missing packaged libardour")
    for _, file in ipairs({"luasession", "backends/libdummy_audiobackend.so", "LV2/calf.lv2/calf.so"}) do
        assert(mapped[arg[2] .. "/lib/ardour9/" .. file], "wrong mapping " .. file)
    end
    route:set_meter_point(ARDOUR.MeterPoint.MeterPostFader)
    local meter = route:peak_meter()
    local function send(status, value)
        local m = ARDOUR.RawMidiParser()
        m:process_byte(status)
        m:process_byte(60)
        assert(m:process_byte(value))
        assert(insert:write_immediate_event(Evoral.EventType.MIDI_EVENT, m:buffer_size(), m:midi_buffer()))
    end
    local function measure()
        -- Meter 0 is MIDI. 1 and 2 are the post-fader audio channels.
        return meter:meter_level(1, ARDOUR.MeterType.MeterMaxPeak),
               meter:meter_level(2, ARDOUR.MeterType.MeterMaxPeak)
    end
    sleep(0.25)
    print("BEFORE", measure())
    send(0x90, 80)
    sleep(0.35)
    print("NOTE", measure())
    send(0x80, 0)
    sleep(0.2)
    meter:reset_max()
    sleep(0.15)
    print("AFTER", measure())
    print("INSERT", insert:to_stateful():id():to_s())
end
run()
if create then assert(Session:save_state("") == 0) end
collectgarbage()
close_session()
print("COMPLETE", arg[1])
