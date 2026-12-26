-- SPDX-License-Identifier: GPL-3.0-or-later
-- Invoked by generate.py in a disposable mount namespace.
local phase = arg[1]
local directory = "/work/DubLab"
local no_group = PBD.GroupControlDisposition.NoGroup
local order = ARDOUR.PresentationInfo.max_order
local eq, comp, reverb = "urn:ardour:a-eq", "urn:ardour:a-comp#stereo", "urn:ardour:a-reverb"

local function gain(control, value)
    control:set_value(value, no_group)
end

-- Only the isolated standalone Lua profile is changed. Old CLIs have no
-- barrier, so do not enqueue physical inputs or auto-wire outputs at all.
local manual = ARDOUR.AutoConnectOption.ManualConnect

local function ports_ready()
    assert(ARDOUR.config():get_input_auto_connect() == manual)
    assert(ARDOUR.config():get_output_auto_connect() == manual)
    if Session.wait_for_auto_connect then
        assert(Session:wait_for_auto_connect(5000), "AutoConnect not ready")
    end
end

local function track(name, channels, comment)
    local r = Session:new_audio_track(channels, 2, ARDOUR.RouteGroup(), 1, name,
        order, ARDOUR.TrackMode.Normal, false):front()
    r:set_comment(comment, nil)
    return r
end

local function bus(name, comment)
    local r = Session:new_audio_route(2, 2, ARDOUR.RouteGroup(), 1, name,
        ARDOUR.PresentationInfo.Flag.AudioBus, order):front()
    r:set_comment(comment, nil)
    return r
end

local function wire(src, dst)
    src:output():disconnect_all()
    for ch = 0, 1 do
        assert(src:output():audio(ch):connect(dst:input():audio(ch):name()) == 0, src:name())
    end
end

local function plugin(route, uri, params)
    local p = ARDOUR.LuaAPI.new_plugin(Session, uri, ARDOUR.PluginType.LV2, "")
    assert(not p:isnil(), uri)
    assert(route:add_processor_by_index(p, 0, nil, true) == 0, uri)
    for index, value in pairs(params) do
        assert(ARDOUR.LuaAPI.set_processor_param(p, index, value), uri .. " " .. index)
    end
    return p:to_plugininsert()
end

local function build()
    local main = Session:master_out()
    local a = track("Ника", 1, "Моно → Голоса. Выберите вход микрофона перед записью.")
    local b = track("Ян", 1, "Моно → Голоса. Выберите вход микрофона перед записью.")
    local me = track("M&E", 2, "Музыка и эффекты. ACE Compressor приглушает фон от шины Голоса.")
    local voices = bus("Голоса", "До фейдера → sidechain M&E. После фейдера → Комната и мастер.")
    local room = bus("Комната", "Общая реверберация. Регулируйте возврат фейдером этой шины.")
    -- Waiting at save alone can preserve a late capture or Master connection.
    -- Finish the whole batch before the first manual disconnect/connect.
    ports_ready()
    main:output():disconnect_all()
    for _, route in ipairs({a, b, me, voices, room}) do
        route:input():disconnect_all()
    end
    a:presentation_info_ptr():set_color(0x43bdaeFF)
    b:presentation_info_ptr():set_color(0x69a7f2FF)
    me:presentation_info_ptr():set_color(0xe4a45fFF)
    voices:presentation_info_ptr():set_color(0x65b57aFF)
    room:presentation_info_ptr():set_color(0xb287d7FF)
    wire(a, voices)
    wire(b, voices)
    wire(me, main)
    wire(voices, main)
    wire(room, main)
    plugin(a, eq, {})
    plugin(b, eq, {})
    plugin(room, reverb, {[0]=1, [1]=0.625})
    local duck = plugin(me, comp, {[0]=10, [1]=240, [2]=4, [3]=4, [4]=-28, [9]=1})
    if not duck:has_sidechain() then assert(me:add_sidechain(me:nth_plugin(0))) end
    assert(duck:has_sidechain())
    -- Sum the two pre-fader channels into the mono detector at half gain.
    local key = ARDOUR.LuaAPI.new_send(Session, voices, voices:amp()):to_send()
    assert(not key:isnil())
    key:set_remove_on_disconnect(true)
    gain(key:gain_control(), 0.5)
    for ch = 0, 1 do
        assert(key:output():audio(ch):connect(duck:sidechain_input():audio(0):name()) == 0)
    end
    -- A shared wet-only return follows the voice fader.
    Session:add_internal_send(room, voices:main_outs(), voices)
    local aux = voices:nth_send(1):to_internalsend()
    assert(not aux:isnil())
    gain(aux:gain_control(), 0.125)
end

local function loaded(route, uri, ports)
    local proc = route:nth_plugin(0)
    assert(not proc:isnil() and route:nth_plugin(1):isnil(), route:name())
    local insert = proc:to_plugininsert()
    assert(insert:enabled() and insert:get_count() == 1, uri)
    local instance = insert:plugin(0)
    assert(instance:unique_id() == uri, uri)
    for port, expected in pairs(ports) do
        assert(instance:get_parameter(port) == expected, uri .. " port " .. port)
    end
    return insert
end

local function verify()
    local main = Session:master_out()
    local voices = Session:route_by_name("Голоса")
    local room = Session:route_by_name("Комната")
    local me = Session:route_by_name("M&E")
    for _, name in ipairs({"Ника", "Ян", "M&E", "Голоса", "Комната", "Master"}) do
        local route = Session:route_by_name(name)
        assert(not route:input():physically_connected(), name .. " physical input")
        assert(not route:output():physically_connected(), name .. " physical output")
    end
    local function connected(source, destination)
        assert(source:connected_to(destination:name()), source:name() .. " → " .. destination:name())
    end
    local function check_route(src, dst)
        for ch = 0, 1 do
            connected(src:output():audio(ch), dst:input():audio(ch))
        end
    end
    for _, name in ipairs({"Ника", "Ян"}) do
        local actor = Session:route_by_name(name)
        check_route(actor, voices)
        loaded(actor, eq, {})
    end
    check_route(voices, main)
    check_route(room, main)
    check_route(me, main)
    loaded(room, reverb, {[4]=1, [5]=0.625})
    local duck = loaded(me, comp, {[0]=10, [1]=240, [2]=4, [3]=4, [4]=-28, [9]=1})
    assert(duck:has_sidechain())
    local key = voices:nth_send(0):to_send()
    local aux = voices:nth_send(1):to_internalsend()
    assert(voices:nth_send(2):isnil())
    assert(key:active() and aux:active())
    assert(aux:target_route():name() == room:name())
    assert(key:gain_control():get_value() == 0.5 and aux:gain_control():get_value() == 0.125)
    for ch = 0, 1 do
        connected(key:output():audio(ch), duck:sidechain_input():audio(0))
    end
    return voices, me, key, aux
end

-- Measurement phases operate only on a temporary copy. No save after fader changes.
local function measure(voices, me, key, aux)
    if phase == "duck" or phase == "bed" then gain(voices:gain_control(), 0) end
    if phase == "bed" then gain(key:gain_control(), 0) end
    if phase == "wet" or phase == "dry" then gain(me:gain_control(), 0) end
    if phase == "dry" then gain(aux:gain_control(), 0) end
    local job = Session:simple_export()
    assert(job:set_preset(arg[3]))
    job:set_name(phase)
    job:set_folder("/work/exports")
    job:set_range(0, tonumber(arg[2]))
    assert(job:run_export(), phase)
end

local function run()
    ARDOUR.config():set_input_auto_connect(manual)
    ARDOUR.config():set_output_auto_connect(manual)
    if phase == "create" then
        assert(create_session(directory, "DubLab", 48000))
    else
        assert(load_session(directory, "DubLab"))
    end
    assert(AudioEngine:running() and AudioEngine:current_backend_name() == "Dummy")
    assert(Session:sample_rate() == 48000)
    if phase == "create" then
        build()
    end
    ports_ready()
    local voices, me, key, aux = verify()
    if phase == "create" then
        assert(Session:save_state("") == 0)
    elseif phase == "resave" then
        assert(Session:save_state("Checked") == 0)
    elseif phase ~= "check" then
        measure(voices, me, key, aux)
    end
    for line in io.lines("/proc/self/maps") do
        local path = line:match(" r%-xp .-(/.*)$")
        if path and path:find("/LV2/", 1, true) then print("MAP|" .. path) end
    end
end

run()
collectgarbage()
close_session()
print("COMPLETE|" .. phase)
