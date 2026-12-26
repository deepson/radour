-- SPDX-License-Identifier: GPL-3.0-or-later
-- Reproduce the 200% Studio comparison. Only the isolated example profile
-- is reset by run.sh --gpui --reference. No edits to the mix or playlists.
daw.workspace.reset({})
daw.workspace.panel({panel="dialogue",enabled=false})
daw.workspace.resolution({samples=240})
for _, strip in ipairs(daw.console.snapshot({}).strips) do
    if strip.name=="Ника" then daw.workspace.select({route=strip.id}) end
end
daw.transport.seek({frame=120000})
return daw.session.status({}).frame
