-- SPDX-License-Identifier: GPL-3.0-or-later
ardour {
    ["type"] = "EditorAction",
    name = "DAW Lab — перейти к реплике",
    author = "DAW Lab",
    description = [[Выбрать реплику последней выделенной аудиодорожки или проекта, если дорожка не выбрана. Учитывает опережение и Auto Play.]]
}

function factory ()
    return function ()
        local function message (text)
            text = text:gsub ("&", "&amp;"):gsub ("<", "&lt;"):gsub (">", "&gt;")
            LuaDialog.Message ("Переход к реплике", text, LuaDialog.MessageType.Info, LuaDialog.ButtonType.Close):run ()
        end
        local track, scope = nil, "Проект"
        for route in Editor:get_selection ().tracks:routelist ():iter () do
            local t = route:to_track ()
            if not t:isnil () and not t:to_audio_track ():isnil () then
                track, scope = route:to_stateful ():id ():to_s (), route:name ()
            end
        end

        local history = {}
        local query = { track = track, offset = 0, limit = 16 }
        while true do
            local page, _, reason = ARDOUR.DAWLab.cues_list (query)
            if not page then return message (reason) end
            if page.count == 0 then return message ("Нет подходящих реплик.") end
            local values, first = {}
            for i, row in ipairs (page.rows) do
                local text = (row.actor ~= "" and row.actor .. " — " or "") .. row.text
                text = text:gsub ("%s+", " ")
                local cut = utf8.offset (text, 53)
                if cut then text = text:sub (1, cut - 1) .. "…" end
                local label = string.format ("%06d   %.3f с   %s", query.offset + i, row.start_ms / 1000, text)
                values[label] = row.id
                first = first or label
            end
            if page.next_offset then values["→ Следующая страница"] = "next" end
            if #history > 0 then values["← Предыдущая страница"] = "prev" end
            local status = page.auto_play and "Auto Play включён" or "Auto Play выключен"
            local title = string.format ("%s · Реплик — %d · %s", scope, page.count, status)
            local result = LuaDialog.Dialog (title, {
                { type = "dropdown", key = "cue", title = "Реплика", values = values, default = first }
            }):run ()
            if not result or not result.cue then return end
            query.if_version = page.version
            if result.cue == "next" then
                table.insert (history, query.offset)
                query.offset = page.next_offset
            elseif result.cue == "prev" then
                query.offset = table.remove (history)
            else
                local target, _, error_text = ARDOUR.DAWLab.cues_locate {
                    track = track, cue_id = result.cue, if_version = page.version
                }
                if not target then message (error_text) end
                return
            end
        end
    end
end
