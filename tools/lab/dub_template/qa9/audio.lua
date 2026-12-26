-- SPDX-License-Identifier: GPL-3.0-or-later
-- Run only from audit.py with the synthetic copy and a private Dummy profile.
local phase, frames, preset = arg[1], tonumber(arg[2]), arg[3]
local function set(control, value)
    control:set_value(value, PBD.GroupControlDisposition.NoGroup)
end

local function ports()
    assert(AudioEngine:running() and AudioEngine:current_backend_name() == "Dummy")
    assert(Session:wait_for_auto_connect(5000), "AutoConnect timeout")
    for route in Session:get_routes():iter() do
        assert(not route:input():physically_connected(), route:name() .. " input")
        assert(not route:output():physically_connected(), route:name() .. " output")
    end
    for ch = 0, 1 do
        assert(not Session:master_out():output():audio(ch):connected(), "Master output")
    end
end

local function automate(control)
    local list = control:alist()
    local points = {{0, 0.5}, {48000, 0.5}, {52800, 0.25}, {100800, 0.25},
                    {105600, 1.0}, {192000, 1.0}}
    if phase == "auto" then
        assert(list:size() == 0, "pre-existing gain automation")
        for _, pair in ipairs(points) do
            list:editor_add(Temporal.timepos_t(pair[1]), pair[2], false)
        end
        control:set_automation_state(ARDOUR.AutoState.Play)
    end
    assert(control:automation_state() == ARDOUR.AutoState.Play)
    assert(list:size() == #points, "wrong point count " .. list:size())
    for _, pair in ipairs(points) do
        assert(math.abs(list:eval(Temporal.timepos_t(pair[1])) - pair[2]) < 1e-6, "gain point")
    end
    if phase == "auto" then assert(Session:save_state("QA") == 0) end
end

local function run()
    local state = phase == "reload" and "QA" or "DubLab"
    assert(load_session("/work/DubLab", state))
    ports()
    assert(Session:sample_rate() == 48000 and Session:name() == "DubLab")
    local a, b = Session:route_by_name("Ника"), Session:route_by_name("Ян")
    local voices = Session:route_by_name("Голоса")
    local me = Session:route_by_name("M&E")
    local room = Session:route_by_name("Комната")
    local key = voices:nth_send(0):to_send()
    local aux = voices:nth_send(1):to_internalsend()
    local detector = me:nth_plugin(0):to_plugininsert()
    assert(detector:has_sidechain() and detector:enabled())
    assert(detector:plugin(0):unique_id() == "urn:ardour:a-comp#stereo")
    assert(detector:plugin(0):get_parameter(9) == 1)
    assert(room:nth_plugin(0):to_plugininsert():plugin(0):unique_id() == "urn:ardour:a-reverb")
    assert(aux:target_route():name() == room:name() and key:active() and aux:active())
    assert(not key:output():physically_connected() and not detector:sidechain_input():physically_connected())
    for ch = 0, 1 do
        assert(key:output():audio(ch):connected_to(detector:sidechain_input():audio(0):name()))
    end
    if phase == "auto" or phase == "reload" then automate(voices:gain_control()) end

    -- Save the real mix before any of the measurement-only fader changes.
    if phase == "full" then
        assert(Session:save_state("") == 0)
    elseif phase == "again" then
        -- No adjustment on the reopened mix.
    elseif phase == "duck" or phase == "bed" or phase == "onekey" then
        set(voices:gain_control(), 0)
        if phase == "bed" then set(key:gain_control(), 0) end
        if phase == "onekey" then set(b:gain_control(), 0) end
    else
        set(me:gain_control(), 0)
        -- Isolate gain automation from the return even during digital silence.
        if phase == "auto" or phase == "reload" then set(room:gain_control(), 0) end
        if phase ~= "wet" then set(aux:gain_control(), 0) end
        if phase == "nika" then set(b:gain_control(), 0) end
        if phase == "yan" then set(a:gain_control(), 0) end
    end
    ports()
    local job = Session:simple_export()
    assert(job:set_preset(preset))
    job:set_name(phase)
    job:set_folder("/work/exports")
    job:set_range(0, frames)
    assert(job:run_export(), phase)
    ports()
    for line in io.lines("/proc/self/maps") do
        local path = line:match(" r%-xp .-(/.*)$")
        if path then print("MAP|" .. path) end
    end
end

run()
collectgarbage()
close_session()
print("COMPLETE|" .. phase)
