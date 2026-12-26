-- SPDX-License-Identifier: GPL-3.0-or-later
ardour {
    ["type"] = "EditorAction",
    name = "DAW Lab — диапазоны по репликам",
    author = "DAW Lab",
    description = [[Создать именованные диапазоны проекта или выбранной аудиодорожки. Для отмены снова вызовите это действие в той же сессии. Ctrl+Z к этим пакетам не применяется.]]
}

function factory ()
    -- Locations has no memento binding. Keep a private undo stack in this
    -- action instance. Never start an empty transaction in Session history.
    local owner, batches, busy = nil, {}, false
    local limit, day = 200, 86400000
    local title = "Диапазоны по репликам"

    local function message (body, question)
        body = body:gsub ("&", "&amp;"):gsub ("<", "&lt;"):gsub (">", "&gt;")
        local kind = question and LuaDialog.MessageType.Question or LuaDialog.MessageType.Info
        local buttons = question and LuaDialog.ButtonType.Yes_No or LuaDialog.ButtonType.Close
        return LuaDialog.Message (title, body, kind, buttons):run () == 3
    end

    local function check (condition, reason)
        if not condition then error (reason, 0) end
    end

    local function guard ()
        check (Session and rawequal (Session, owner), "Сессия сменилась. Запустите действие заново.")
        check (Session:writable (), "Проект доступен только для чтения.")
        check (Session:record_status () == ARDOUR.Session.RecordState.Disabled,
               "При записи и готовности к ней изменение диапазонов запрещено.")
    end

    local function selected ()
        local id, name
        for route in Editor:get_selection ().tracks:routelist ():iter () do
            local t = route:to_track ()
            if not t:isnil () and not t:to_audio_track ():isnil () then
                id, name = route:to_stateful ():id ():to_s (), route:name ()
            end
        end
        return id, name
    end

    local function label (row)
        local text = (row.actor ~= "" and row.actor .. " — " or "") .. row.text
        text = text:gsub ("[%c%s]+", " "):gsub ("^ +", ""):gsub (" +$", "")
        local cut = utf8.offset (text, 73)
        if cut then
            -- Do not merge two lines with the same long prefix.
            local h = 0
            for i = 1, #text do h = (h * 31 + text:byte (i)) & 0xffffffff end
            text = text:sub (1, cut - 1) .. string.format ("… %08x", h)
        end
        return "Реплика · " .. text
    end

    local function key (start, finish, name)
        return start:str () .. "/" .. finish:str () .. "/" .. name
    end

    local function prepare (track, role, shift, version)
        guard ()
        if track then check (selected () == track, "Выделение дорожек изменилось.") end
        local rate = Session:sample_rate ()
        local beats = Session:cfg ():get_default_time_domain () == Temporal.TimeDomain.BeatTime
        local function position (ms)
            check (ms >= 0, "Сдвиг выводит реплику за границы времени.")
            local p = Temporal.timepos_t (math.floor (ms * (rate / 1000) + 0.5))
            -- Locations follows the session clock. Compare the stored ticks
            -- in musical sessions, not the pre-quantization sample value.
            if beats then p = Temporal.timepos_t.from_ticks (p:ticks ()) end
            return p
        end

        local query = {track = track, role = role, limit = 100, if_version = version}
        local plan, seen, bytes = {}, {}, 0
        repeat
            local page, _, reason = ARDOUR.DAWLab.cues_list (query)
            check (page, reason)
            check (page.count <= limit, "Найдено " .. page.count .. " реплик. Предел — 200. Уточните роль или фильтр дорожки.")
            if not query.offset then
                check (math.abs (page.offset_ms + shift) <= day, "Суммарный сдвиг превышает сутки.")
                plan.count, plan.version, plan.warning = page.count, page.version, page.warning
                for loc in Session:locations ():list ():iter () do
                    if loc:is_range_marker () then
                        seen[key (loc:start (), loc:_end (), loc:name ())] = true
                    end
                end
            end
            for _, row in ipairs (page.rows) do
                bytes = bytes + #row.text + #row.actor
                check (bytes <= 1024 * 1024, "В выборке больше 1 МиБ текста. Уточните фильтр.")
                local a, b = position (row.start_ms + shift), position (row.end_ms + shift)
                local first, last = a:samples (), b:samples ()
                check (first >= 0 and last > first, "После пересчёта времени получился пустой диапазон.")
                local name = label (row)
                local k = key (a, b, name)
                if not seen[k] then
                    seen[k] = true
                    table.insert (plan, {a=a, b=b, name=name, key=k, first=first, last=last})
                end
            end
            query.offset, query.if_version = page.next_offset, page.version
        until not query.offset
        return plan
    end

    local function confirm (plan, scope, undo)
        local rate = Session:sample_rate ()
        local lines = {scope, (undo and "Удалить диапазонов — " or "Создать диапазонов — ") .. #plan}
        if not undo then
            table.insert (lines, "Найдено — " .. plan.count .. "    Пропущено повторов — " .. (plan.count - #plan))
            if plan.warning ~= "" then table.insert (lines, plan.warning) end
        end
        table.insert (lines, "")
        for i = 1, math.min (5, #plan) do
            local item = plan[i]
            table.insert (lines, string.format ("%.3f–%.3f с   %s", item.first / rate, item.last / rate, item.name))
        end
        if #plan > 5 then table.insert (lines, "Ещё — " .. (#plan - 5)) end
        if not undo then
            table.insert (lines, "\nДля отмены снова запустите это действие до закрытия проекта. Ctrl+Z не применяется.")
        end
        return message (table.concat (lines, "\n"), true)
    end

    local function undo_batch (batch)
        local function verify ()
            guard ()
            local live = {}
            for loc in Session:locations ():list ():iter () do
                if loc:flags () == ARDOUR.LocationFlags.IsRangeMarker and not loc:locked () then
                    local k = key (loc:start (), loc:_end (), loc:name ())
                    live[k] = live[k] and "duplicate" or loc
                end
            end
            local remove = {}
            for i, item in ipairs (batch) do
                -- LuaBridge compares Location pointers. Do not call a method
                -- on a remembered wrapper: its Location could have gone away.
                local loc = live[item.key]
                check (loc == item.ref and loc:start ():samples () == item.first and loc:_end ():samples () == item.last,
                       "Диапазоны пакета изменились или заблокированы. Отмена остановлена.")
                remove[i] = loc
            end
            return remove
        end
        verify ()
        if not confirm (batch, "Отменить последний пакет?", true) then return end
        local remove = verify ()
        local locations = Session:locations ()
        for _, loc in ipairs (remove) do locations:remove (loc) end
        table.remove (batches)
    end

    local function apply (plan)
        local locations, created = Session:locations (), {}
        local ok, reason = pcall (function ()
            for i, item in ipairs (plan) do
                guard ()
                local loc = locations:add_range (item.a, item.b)
                check (loc, "Не удалось создать диапазон.")
                created[i], item.ref = loc, loc
                loc:set_name (item.name)
                check (key (loc:start (), loc:_end (), loc:name ()) == item.key, "Границы диапазона изменились.")
            end
        end)
        if not ok then
            for i = #created, 1, -1 do locations:remove (created[i]) end
            error (reason, 0)
        end
        for _, item in ipairs (plan) do item.a, item.b = nil, nil end
        table.insert (batches, plan)
    end

    local function run ()
        if not rawequal (Session, owner) then owner, batches = Session, {} end
        guard ()
        local track, name = selected ()
        local choices = {["Весь проект"] = "project"}
        local default = "Весь проект"
        if track then
            default = "Дорожка · " .. name
            choices[default] = "track"
        end
        if #batches > 0 then choices["Отменить последний пакет"] = "undo" end
        local options = LuaDialog.Dialog (title, {
            {type="dropdown", key="scope", title="Действие", values=choices, default=default},
            {type="entry", key="role", title="Роль (пусто — все найденные)", default=""},
            {type="entry", key="shift", title="Дополнительный сдвиг, мс", default="0"}
        }):run ()
        if not options then return end
        guard ()
        if options.scope == "undo" then return undo_batch (batches[#batches]) end
        check (options.scope == "project" or (options.scope == "track" and track), "Выберите область поиска.")
        local shift = options.shift:match ("^%s*([+-]?%d+)%s*$")
        shift = tonumber (shift)
        check (shift and shift >= -day and shift <= day, "Введите целое число миллисекунд в пределах ±86 400 000.")
        if options.scope == "project" then track, name = nil, "Весь проект" end
        local role = options.role:match ("%S") and options.role or nil
        local plan = prepare (track, role, shift)
        if plan.count == 0 then return message ("Подходящих реплик нет.") end
        if #plan == 0 then return message ("Все диапазоны уже существуют.") end
        local scope = name .. (role and " · " .. role or "")
        if shift ~= 0 then scope = scope .. string.format (" · %+d мс", shift) end
        if not confirm (plan, scope, false) then return end

        -- The dialog runs a nested event loop. Recheck both the cue version
        -- and the actual additions after returning from it.
        local fresh = prepare (track, role, shift, plan.version)
        local changed = "Список диапазонов изменился. Откройте предпросмотр заново."
        check (#plan == #fresh, changed)
        for i, item in ipairs (fresh) do
            local old = plan[i]
            check (item.key == old.key and item.first == old.first and item.last == old.last, changed)
        end
        apply (fresh)
    end

    return function ()
        if busy then return end
        busy = true
        local ok, reason = pcall (run)
        if not ok then message (tostring (reason)) end
        busy = false
    end
end
