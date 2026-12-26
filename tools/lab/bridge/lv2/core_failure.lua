-- SPDX-License-Identifier: GPL-3.0-or-later
ardour { ['type'] = 'dsp', name = 'D8 ordinary failure', author = 'DAW Lab', category = 'Utility' }

function dsp_ioconfig()
    return { { audio_in = 2, audio_out = 2 } }
end

local seen = 0
function dsp_run(ins, outs, n)
    -- In this fixture Dummy runs 1024, bounce runs 8192.
    if Session:engine():freewheeling() or n > 1024 then
        seen = seen + n
        if seen > 32768 then error('D8 injected LuaProc failure') end
    end
    for ch = 1, 2 do
        if ins[ch] ~= outs[ch] then outs[ch]:copy_vector(ins[ch], n) end
    end
end
