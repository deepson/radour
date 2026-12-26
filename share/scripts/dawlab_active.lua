-- SPDX-License-Identifier: GPL-3.0-or-later
ardour {
    ["type"] = "EditorAction",
    name = "DAW Lab — активные реплики проекта",
    author = "DAW Lab",
    description = [[Показать реплики под курсором, включая наложения. Транспорт не меняется.]]
}

function factory ()
    return function ()
        local page, _, reason = ARDOUR.DAWLab.cues_list { active_only = true, limit = 8 }
        local lines = {}
        if not page then
            lines[1] = reason
        elseif page.count == 0 then
            lines[1] = "Под курсором нет реплик."
        else
            for _, row in ipairs (page.rows) do
                local text = (row.actor ~= "" and row.actor .. " — " or "") .. row.text
                text = text:gsub ("%s+", " ")
                local cut = utf8.offset (text, 97)
                table.insert (lines, cut and text:sub (1, cut - 1) .. "…" or text)
            end
            if page.count > #page.rows then
                table.insert (lines, "Ещё реплик — " .. (page.count - #page.rows))
            end
        end
        -- LuaDialog.Message interprets Pango markup.
        local body = table.concat (lines, "\n"):gsub ("&", "&amp;"):gsub ("<", "&lt;"):gsub (">", "&gt;")
        LuaDialog.Message ("Активные реплики", body, LuaDialog.MessageType.Info, LuaDialog.ButtonType.Close):run ()
    end
end
