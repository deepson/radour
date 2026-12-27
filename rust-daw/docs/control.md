# Controlling the editor with Lua and MCP

**English** · [Русский](control.ru.md) <!-- languages -->

The `--lua` and `--mcp` modes open the editor in a GPUI window. Each launch controls its own instance and the current project in that instance. Choose one mode at a time. Neither option works with `--render`. If you have not selected a source, you can work with the demo project.

The demo project provides **16 tools**. The `--live` mode has a separate catalog of **364 commands**, including 20 music commands. Run `./run.sh --gpui --music --mcp` to open a session with two LV2 instruments. The [M2 guide](../../doc/lab/lanes/gpui-music.md) covers the music command fields and includes a Lua example. Both interfaces share the same registry, type checks, and range checks. The catalog excludes running Lua from MCP, shell access, file operations, arbitrary plugins outside the distribution, and control of unrelated sessions. The [API specification](automation-api.md) describes the next steps in the port.

## Recording diagnostics

In a live session, `session.status` returns the engine-wide `xruns` count and counters for the current window. `last_capture_xruns` counts XRUNs during the last completed take. `capture_xruns_total` sums them across completed takes. Canceling a take leaves these counters intact. `failed_takes` counts channel recording failures reported when a take ends. Other versions may omit these fields. The counters are not saved in the session. After an XRUN, check the audio and marker positions. If a recording error appears, check the files in the working copy. Recording shortcuts remain local.

## Live session control (M3) and video editing (V1)

Running `./run.sh --gpui --workspace --mcp` gives the client access to the live session copy. Set the environment variable `DAW_MCP_READ_ONLY=1` to restrict MCP to read-only access. The [registry](../crates/control/src/lib.rs) defines names, types, and ranges. The table lists required argument fields. For requests with no fields, pass an empty object.

| Operation | Arguments and result |
|---|---|
| `session.key` | `root` ranges from 0 to 11 starting at C. Choose `intervals` from `music.snapshot().properties.key.modes`. Bit n represents n semitones above the tonic. For example, `daw.session.key({root=9,intervals=1453})` selects A minor. This command requires a stopped transport and leaves note pitches unchanged. The list returns numeric IDs and names from the libardour registry |
| `music.tuning` | With the transport stopped, pass `before` from `music.snapshot().tuning.id` and two names from `tunings`. The `scl` field specifies the scale and `kbm` the keyboard mapping. An empty `kbm` maps keys directly from C4, with A4 = 440 Hz. Leave both fields empty to revert to `session.key`. The project stores the numeric data. The synthesizer and MIDI stream remain unchanged |
| `session.timecode` | Choose `format` from the list in the schema. There are 12 options, including `29.97df` (30000/1001) and `29.97000df` (exactly 29.97). The audio sample rate stays the same |
| `session.timecode_offset` | `samples` is a signed offset of up to one day at 48 kHz. A positive offset advances the clock display |
| `session.option` | Pass `key` and a Boolean `enabled`. Valid keys are `transport_fades`, `monitor_fades`, `region_fades`, `show_fades`, `number`, `take`, `midi_opaque`, and `count_in`. Separate settings control whether fades are visible (`show_fades`) and whether they apply during playback (`region_fades`) |
| `session.take_name` | `name` sets the prefix for subsequent recordings. Enable `take` to use it |
| `session.media` | Choose `file` from `wav`, `bwf`, `mbwf`, `w64`, `caf`, `rf64`, `rf64wav`, or `flac`, and `bits` from 16, 24, or 32 (float, except for FLAC). Both settings take effect together. These five operations require the transport to be stopped, recording disarmed, and external sync off. Read the settings from `music.snapshot().properties` and the dialog state from `workspace.status().session_properties` |
| `session.versions` | No parameters. Returns the snapshot names in the working copy (`names`), the active name (`active`), and a flag for unsaved changes (`dirty`). |
| `session.branch` | `name` (1–80 characters, up to 160 bytes, no extension), `activate` (Boolean). Creates a new snapshot file through libardour while stopped. With `true`, subsequent saves go to this file. Existing files are never overwritten. The active name also appears in `session.status.snapshot`. Undo commands leave the files intact. |
| `video.snapshot` | For a [linked project](../../doc/lab/lanes/gpui-video.md). Returns `rate`, `end`, `fps`, `frame_ticks`, `ticks_per_second`, the `video` and `audio` arrays, the cue count `captions`, the `track` field, and the `undo` and `redo` history depths. Each clip has `start`, `end`, and `offset` in samples, plus `ticks`, `duration_ticks`, and `in_ticks` in ticks. The end is exclusive |
| `video.step` | The Boolean `forward` sets the direction of a single-frame step. Returns the transport state |
| `video.edit` | The `edit` string accepts `split`, `in`, `out`, `left`, `right`, `remove`, `undo`, or `redo`. With the transport stopped, the command acts at the cursor, saves the working copy, and returns the state of the video edit |
| `workspace.status` | Returns `layout` preferences, the `selected` strip, the view’s `start` and `span` in samples, window dimensions, DPI, display count, and availability of the frame and thumbnails. `lanes` holds per-track overrides by ID. `waveforms` counts pending, ready, and failed waveform projections. The `probe` under the pointer reports a one-based channel number, `start`, exclusive `end`, signed `low` and `high` values, and `rms` in linear units with static gain applied. Returns `null` if no measurement is available |
| `workspace.review` | No parameters. Returns a single read-only snapshot of the context for a review note in the open GPUI window. Includes project and activation IDs, revision, selection, transport and cursor positions, cue boundaries, the frame in the edit, and source ticks. [Fields and example](review.md#context-of-the-open-editor) |
| `workspace.show` | `page` accepts `editor`, `mixer`, `split`, `piano`, `recorder`, or `cues`. The piano roll requires a MIDI region |
| `workspace.panel` | `panel` accepts `strip`, `routes`, `devices`, `video`, `regions`, `ruler`, `dialogue`, `cue_tools`, `clip_tools`, `master`, `heights`, and the ruler names `minutes`, `timecode`, `samples`, `beats`, `tempo`, `ranges`, or `positions`. The `enabled` field is Boolean. Limited space temporarily restricts the view |
| `workspace.resolution` | `samples` sets the number of samples per physical pixel at ×1, from 1 to 1048576. Zero fits the session in the view. Resets horizontal zoom |
| `workspace.grid` | `snap` is Boolean. `grid` accepts `bar`, `quarter`, `eighth`, `sixteenth`, `thirtysecond`, `triplet`, `frame`, `second`, `tenth`, `sample`, `edges`, or `marks`. Tempo-based divisions require `music.snapshot.simple` |
| `workspace.clock` | `secondary` selects the second clock. `mode` accepts `bbt`, `timecode`, `minutes`, `seconds`, or `samples` |
| `location.add` | `name` is 1 to 128 characters long. Specify `start` and `end` in session samples. Equal boundaries create a point marker. The `markers` and `ranges` lists include IDs and the `editable` flag. Read both lists from `music.snapshot` |
| `location.midi_scene` | With the transport stopped, assign a bank and program change to a regular marker by `id`. Set `channel` to 0…15, `bank` to 0…16383 (128×MSB+LSB), and `program` to 0…127. Use −1 to skip a command. Setting both values to −1 removes the assignment. Read the current values from `music.snapshot().markers[].midi_scene`. The «Позиции» (Positions) window displays each value incremented by one, with zero indicating a skipped command. |
| `location.flag` | `id`, `flag` (hidden, locked, cd, or section), `enabled`. Look for `configurable` entries in the markers, ranges, and hidden_locations lists returned by `music.snapshot`. Regular markers can be unlocked or unhidden. Changing a marker’s type requires it to be visible and unlocked. CD markers and arrangement boundaries use different modes. Cue markers retain their type. |
| `location.cd_text` | CD marker `id`, `key`, `value`. Use up to 12 characters for isrc and up to 100 for performer or composer. Set scms or preemph to “on” to enable it. An empty string removes one field. Turning off the CD flag preserves the original data. |
| `location.rename` / `location.move` / `location.remove` | Pass `id`. Renaming requires `name`. Moving requires `start` and `end` and must preserve the marker type. The engine must be stopped. These operations share the `edit.undo` and `edit.redo` history |
| `workspace.tool` | `mode` selects the `smart`, `object`, `range`, `cut`, `stretch`, or `draw` tool |
| `workspace.time_selection` | `start`, `end` in samples. Selects time without selecting channels, just like dragging the upper red triangles. Read `selection.timeline` for the time selection and `selection.ranges` for tracks as before. Undo through workspace.selection_history |
| `arrangement.edit` | `id` identifies the first section boundary. Set `mode` to copy, move, or delete. For a copy or move, `at` specifies the new section start in samples. For deletion, set it to 0. Affects **all playlists**, including inactive ones, as well as MIDI, automation, and markers. Subtitle timings stay in place. Requires a stopped transport, constant tempo and meter, and no linked video edit. Undo through edit.undo |
| `location.section`, `location.cd`, `location.cue` | Pass `start` in samples and `name` for the marker. For Cue, also pass `cue` from 0 to 15 for A…P, or −1 to stop all scenes. The markers list returned by music.snapshot includes kind and the cue number. For a boundary marker, frame equals end. To select a section, use the frame values of two consecutive section markers with workspace.time_selection. In a music session, the sample position rounds to the nearest tick. Edit while stopped. These operations share the edit.undo and edit.redo history |
| `review.list` | Local review notes. `first` starts at 0. Returns up to 16 items. `available` indicates whether coordinates are still available. The `token` covers the entire revision |
| `review.add` | Create a [review note](review.md#audio-and-text-notes) with explicit `start`, `end`, `track`, up to 768 characters of `text`, and a `token` from the list or `review_token` from the context. Zero boundaries and `project` create a text-only note |
| `review.take` | Create a [take note](review.md#attach-a-note-to-a-take) with `region`, `start`, `end`, `text`, and a `token` from `review.list`. Specify boundaries within the region in session samples. After a move, `review.list` returns the current position. |
| `review.cue` | Create a [cue note](review.md#attach-a-note-to-a-cue) for embedded subtitles. Pass a `token` from `review.list`, the `index` and `cue_token` from a `cue.list` row, and `text`. |
| `review.copy_frame` | Read an open note by `id`. Returns a `packet` string containing coordinates and text, up to 4096 bytes. Leaves the system clipboard untouched |
| `review.preview_frame` | Given a `packet` from a previous edit, returns the local `position`, `note`, and `token` without changing the session |
| `review.paste_frame` | [Confirm the transfer](review.md#one-note-in-two-cuts) with the same `packet`, `token`, and `frame = position.frame`. The transport must be stopped. Undo locally through `edit.undo` |
| `review.frame` | Mark a [frame area](review.md#mark-an-area-of-a-frame) in a linked edit using `token`, `frame` from `workspace.review.picture`, `area` in millionths, and `text`. Read the current position from `review.list` |
| `review.resolve` | Pass `id`, the current `token`, and `resolved` to close or reopen a note. List changes require a stopped transport, support `edit.undo`, and are saved through `session.save` |
| `cue.inbox` | Returns `files`, a list of regular SRT, ASS, and SSA files in the working session’s Import folder |
| `cue.import` | Pass a `file` name from cue.inbox. Replaces the text and rules for all roles and embeds the original bytes in the session. Requires a stopped transport. Undo through edit.undo |
| `cue.replace_text` | Pass `index` and `token` from a fresh page of `cue.list`. Supply `lines` as 1 to 64 nonempty lines of up to 4096 characters each. Requires embedded subtitles and a stopped transport. A change to the selection or version may invalidate the token. Check the text and role before retrying. Never retry automatically. Undo through `edit.undo` and write to the session copy through `session.save` |
| `cue.configure` | Set `track` to project or an audio track ID. The `pattern` regular expression matches the role name. An empty string with `auto=true` uses the track name. If nothing matches, all roles are visible. `visible` controls visibility, `lead` sets the lead-in to 0…30 000 ms, and `offset` shifts timing by up to ±86 400 000 ms. Changes the current selection returned by cue.list with the settings and override fields. Undo through edit.undo |
| `cue.segment` | Pass `index` in the current cue.list selection, `action`, and `tail_ms` from 0 to 30 000. The listen action plays the exact interval. The context action adds time before and after it. The loop and punch actions only set boundaries while stopped. Neither action enables its mode or starts recording. Pass tail_ms=0 for the three actions without padding. Undo boundary changes through edit.undo |
| `workspace.cue_select` | `first` is zero-based. `count` ranges from 1 to 128. Selects the time covered by consecutive rows in the current selection on the role track, or on the selected audio track for project-wide cues. Merges overlaps. Restore the previous selection through workspace.selection_history |
| `workspace.cue_tail` | `ms` ranges from 0 to 30 000 for the «Прослушать с отступами» (Listen with padding) menu item. The default is 500. Read layout.cue_tail. Undo through workspace.history |
| `workspace.bindings` | No arguments. Returns current and default shortcuts in `bindings[]` with stable id values. The local field identifies changes available only from the user’s keyboard |
| `workspace.bind` | `id`, `key`. For example, next_cue and Shift+F2. An empty string clears the binding. Use “default” to restore the original. Already assigned shortcuts and local commands are rejected. Undo through workspace.history |
| `workspace.keymap` | Set `profile` to `ardour` or `lab`. Read it from `workspace.status.keymap` |
| `workspace.edit_point` | Set `source` to `mouse` or `playhead`. This sets the edit point for S, V, and fades. Outside the tracks, the transport position applies |
| `workspace.edit_mode` | Set `mode` to `slide`, `lock`, `ripple`, `ripple_audio`, or `interview`. Ripple applies when cutting or deleting ranges and when pasting from the clipboard. In `lock` mode, dragging preserves the sample position but allows moves between tracks. Read the mode from `workspace.status.edit_mode` |
| `workspace.browser` | Open a list in the editor. `page` accepts tracks, sources, regions, groups, or markers. `query` accepts up to 128 characters or an empty string. `order` accepts default, name, channels, position, length, tags, or effects. `descending` reverses the order. `workspace.status.browser` returns the settings, `total`, and the first 256 IDs. Close the list through `workspace.panel` with `panel="regions"` |
| `workspace.select_xrun` | `forward` sets the search direction from the current position, wrapping at the end or beginning. Selects visible regions with the nearest saved XRUN marker. Returns `frame` and `regions`. The transport stays in place until `transport.seek`. Read the number of affected regions, including hidden ones, from `workspace.status.xrun_regions` |
| `workspace.select_objects` | `regions` contains 1 to 256 distinct IDs on visible audio tracks. The last region gets focus. Read the selection from `workspace.status.selection.regions` |
| `workspace.select_ranges` | `tracks` contains 1 to 256 distinct strip IDs. `ranges` contains 1 to 128 [start, end) pairs in samples. `workspace.status.selection` returns the tracks, ranges, and availability of undo and redo |
| `workspace.selection_history` | `redo=false` undoes the selection and `true` restores it. Selection history leaves the session unchanged |
| `workspace.selection_action` | Set `action` to `all`, `invert`, or `clear`. Inverting selects the remaining tracks with the same boundaries |
| `workspace.range` | `route`, `start`, `end`. Selects a range in R mode. Pass the boundaries in either order. Equal boundaries clear the selection. Audio stays intact |
| `workspace.select` | `route` is the strip ID as a string |
| `workspace.fx_waves` | `enabled` displays the signal after Region FX when waveform processing is active. `workspace.status.fx_waves` reports the user’s choice (`enabled`), compatibility with the current waveform mode (`active`), `ready` and `pending` IDs, reasons for `skipped` regions, and PCM size in `bytes`. Calculation runs while stopped for mono or stereo regions up to 30 seconds and 2 880 000 values, with limits of 32 regions and 64 MiB. The setting is saved in the profile. The commands provide no file access. |
| `workspace.wave_style` | `rectified` folds both polarities into absolute values. `zero` shows the zero line in bipolar mode. `processed` includes envelopes and fades. With `false`, region gain still applies. All three fields are Boolean. Display only |
| `workspace.waveform` | `gain` accepts 1, 2, 4, or 8. `log` and `rms` are Boolean. `zoom_power` ranges from 0 to 30 and sets the exponent for power-of-two time scaling. Audio stays unchanged |
| `workspace.layers` | `route` is an audio track ID. Set `mode` to `stacked` (separate layers) or `overlaid` (overlapping layers). Read the result from `lanes[id].stacked`, which defaults to false if the entry is absent. Uses separate view history and leaves audio unchanged. |
| `workspace.lane` | `route` identifies a track or bus other than the master. Set `height` to 26–768 logical pixels or 0 to use the global setting. `narrow` narrows the mixer strip. `visible` controls the visibility of both the track and its strip. Both fields are Boolean |
| `workspace.follow` | `mode` accepts `off`, `page`, `smooth`, or `fixed`. The `reduced` field is Boolean |
| `workspace.history` / `workspace.reset` | History takes a Boolean `redo`. Reset takes no fields. Global settings are saved in the profile and per-track settings alongside the working copy |
| `console.playlist` | `route`, `playlist`, `mode`, `name`. For `use`, pass the target playlist ID. For `copy`, `new`, `rename`, or `clear`, pass the current playlist ID. Leave the name empty only for `use` and `clear`. The `console.snapshot.strips[].playlists` list includes the ID, name, group, active status, editability, and region count. |
| `console.playlists` | `tracks` contains unique track IDs. `mode=new/copy` creates a shared set with the specified `name`. The `use` mode selects it by `group`, and `first` returns each track to its first playlist. Leave unused `name` and `group` strings empty. Requires a stopped transport and creates a single history entry. |
| `console.freeze` | `route`, `enabled`. Freeze an audio track within the session boundaries or restore its original playlist. Stop the transport and ensure recording is off. `console.snapshot.strips[].frozen` reports the track state. `slots[].frozen` identifies the slots included in the file. The freeze stops before the first active send or insert with a connected sidechain. `edit.undo` and `edit.redo` reuse the same file. |
| `console.active` | `route` and `enabled` switch a single track or bus on or off. Read the `active` flag in `console.snapshot`. Stop the transport first. |
| `console.remove_tracks` | Removes the tracks and buses specified in the `tracks` array of 1–16 distinct IDs from the working session. Disconnect external ports first. Files and unused playlists are preserved. Until restart, `edit.undo` restores all strips with their sends and connections. The command removes them directly. Read the local dialog state from `workspace.status.remove_dialog`. |
| `console.duplicate` | `tracks` is a nonempty list of unique IDs for regular tracks or buses. `count` sets the number of copies of each, up to 16 new channels in total. Requires a stopped transport. `playlist` accepts `copy` or `new`. `at` accepts `first`, `before`, `after`, or `last`. Main port routing within the session and internal AUX sends are preserved. External ports stay disconnected. `workspace.status.duplicate_dialog` shows the open dialog’s settings. See `console.snapshot`, `session.regions`, and `music.snapshot` for the result. Undo the whole group of copies in one step. |
| `console.create_at` | Pass the `console.create` fields plus `at` (`first`, `before`, `after`, or `last`), `target` (the reference channel ID for relative placement or an empty string), and `instrument`. For audio, specify `none`. For `midi` and `midi_bus`, set `channels=1` and choose either `none` with `master=false` for event passthrough or `reasonable` for ACE Reasonable Synth with stereo output. For a MIDI track, you can select `octet` for eight independent stereo pairs and MIDI thru. Choose `master=false` for separate buses. With `master=true`, all pairs are summed. Configure MIDI connections separately through `console.midi_patch`. |
| `console.create` | Set `kind` to `track`, `midi`, or `bus`. `channels` specifies 1 to 8 audio inputs. MIDI uses one port and ACE Reasonable Synth. `count` ranges from 1 to 16. `name` is the base name. `master` routes outputs to the master, alternating L and R. The number of audio outputs matches the input count, with a minimum of two. Get the array of new `id` values by comparing `console.snapshot` results before and after the operation. Undo the batch in one step |
| `music.transfer` | Pass `clip`, `track`, and the destination position `at` in samples. `mode` accepts `move` (keep the ID), `link` (a new region sharing the source), or `fork` (an independent part). MIDI tracks only. The destination can be the same track. |
| `music.trim`, `music.split` | Pass `clip` and a position `at` in samples. To trim, set `edge` to `left` or `right`. Positions are stored in ticks. Splitting creates two new IDs and retains the shared source. |
| `music.flag`, `music.rename`, `music.delete` | For the current MIDI region `clip`. Set `flag` to `muted`, `opaque`, or `position_locked` and pass a Boolean `enabled`. To rename, pass `name`. In `music.snapshot.clips`, `region_name` gives the region name, `name` the track name, `layer` the layer, and `source` the shared source. With multiple tempo points, `note_frames` contains the start and end of each note in session samples, in the order of `notes`. |
| `music.region` | `track` is the MIDI track ID. `start` and `end` bound an unoccupied range in session samples, with an exclusive end. In `music.snapshot.clips`, times appear in both ticks and samples. For `music.add`, set `clip` to the `id` of the newly created region |
| `console.snapshot` | Returns `strips`, `markers`, `effects`, and `mixes`. Mixer scenes in `mixes` include a `slot` number from 1 to 8, a `stored` flag, a `name`, and a `last` flag marking the most recently accessed scene in the current window. For `route` and `slot`, use the `id` of the strip and insert respectively. During playback, read levels from `session.status`, strip peaks from `analysis.peaks`, and up to 32 channels in dB from `analysis.channels[route]`. Silence is `null`. See `meter_channels` for the channel count at the metering point. When `session.status.adjusting` is set, a mixer adjustment is being previewed. During the preview, `console.snapshot` shows the engine’s current values. The revision number updates on button release |
| `console.trim` | `route`, linear `value` from 0.1 to 10 (±20 dB), only when `trim_writable` is set |
| `console.meter_type` | `route`, `type` (peak, peak0, rms, din, nordic, bbc, ebu, k20, k14, k12, vu), `scope` (strip, group, kind, all). Sets the meter type for one strip, its group, all strips of the same kind, or all strips. A single undo restores all previous types. `console.snapshot.strips` includes `meter_type`, `meter_channels` (audio), and `meter_midi` (MIDI). Look up `session.status.analysis` by ID for `channels` (channel peaks in dBFS), `indicators` (other meter types, in dB before scale correction), `midi_activity` (per-port activity from 0 to 1), and `maxima` (peak hold) |
| `console.meter_point` | `route`, `point` (`input`, `pre`, `post`, `output`, `custom`), and `all` to change every strip at once. The strip snapshot returns `meter_point`. In `custom` mode, move the meter through `console.place` |
| `console.meter_reset` | `route` and `all`. Resets the held peak in `session.status.analysis.maxima[route]` without adding a project history entry. Silence is `null` |
| `console.send` | `route`, `target` (audio bus ID), `post`. One internal send per pair of strips. The initial level is −∞. The direct output remains connected |
| `console.room` | `enabled` adds or removes the built-in stereo monitor. Stop the transport and clear Solo first. The selected output pair stays the same. `console.snapshot.room` contains the section state or null. |
| `console.room_switch` | Use `channel=0` for `control=cut, dim, mono`. For the left and right channels, use 1 and 2 respectively. The available controls are `cut, dim, solo, invert`. Set the new state with `enabled`. |
| `console.room_level` | `value` is a linear gain factor. The range for `control=gain` is 0 to `room.max`. For `attenuation` use 0.1 to 1, for `boost` use 1 to √10 and for `background` use 0 to 1. The last control sets the level of channels outside the solo group in SiP mode. |
| `console.room_listen` | `mode` accepts `sip`, `pfl` or `afl`. Like `background`, this setting lasts until the engine exits. Changes are rejected while solo is active. |
| `console.foldback` | `route` is the foldback monitor ID. Create the monitor with `console.create_at` using `kind="foldback"`, `channels=1` or `2`, `at="last"`, `target=""`, `instrument="none"` and `master=false`. Pass 1…32 distinct mono or stereo source IDs in `tracks` and set `mode` to `pre`, `post` or `remove`. Changing the send position preserves its ID, level and pan. One undo step covers the entire group. |
| `console.foldback_mix` | `route` is the monitor ID. Set `mode` to `copy`, `silent` or `unity` to copy the main levels to the corresponding sends, silence the sends or set them to 0 dB, respectively. |
| console.io_add | route, input, channel. Insert a mono ACE EQ before recording (true) or after the channel strip output (false). Channels are zero-based. The io_processors list shows slot, input, channel, uri, value and connected. In the selected workspace.connections cell, the via field contains the processor’s slot, uri and value. External ports can be connected only in GPUI. |
| console.io_level | route, input, channel, slot, value. Set the overall ACE EQ level on the port from −20 to +20 dB. |
| console.io_remove | route, input, channel, slot. Remove the effect if its external side is disconnected. All three operations require the transport to be stopped and support undo. |
| console.port_insert | route, post. With the transport stopped, add a disabled external insert before or after the fader on a standard audio strip. The port_insert fields are width, sends, returns and measured (latency in samples). Use the local mixer to patch the connections, send a test signal and enable the insert. |
| console.port_remove | route, slot. Remove a disabled external insert with no connections. Undo does not create device connections. |
| `console.send_external` | With the transport stopped, create a stereo JACK send for an audio strip. The fields are route and post. The initial level is zero and there are no destinations. `aux.target` returns `JACK:ID`. Select external ports locally. Disconnect active links before removing the send. |
| `console.send_link` | For a stereo send with `slot.aux.panning`, pass route, slot and enabled while the transport is stopped. When enabled is true, the send follows the main strip’s pan. Disable the link to adjust the send independently. |
| `console.send_pan` | `route` is the source ID. For `slot`, use `slots[].id` when `aux.panning.writable` is true, or use `cue_sends[].id`. Set `value` from 0 to 1, with 0.5 at the center. Available when `pan` is set. In `console.snapshot`, the `cue_sends` list is separate from the visible `slots`. The `console.send_gain` and `console.send_enable` commands also apply to these sends. |
| `workspace.foldback_view` | `route` is the monitor ID. Set `enabled` to switch the mixer faders to its sends. `workspace.status.foldback` returns `id`, `show` and the `tracks` list. If there are no monitors, the result is null. |
| `console.send_gain` | `route`, `slot` and a linear `value` from zero to `slot.aux.max`. `slot.aux` also contains `target`, `gain` and `writable`. This field is empty for other types of built-in processors |
| `console.send_enable` | `route`, `slot` and `enabled` to bypass or enable the send |
| `console.send_place` | `route`, `slot` and `post`. Use `false` for pre-fader placement or `true` for the end of the chain |
| `console.send_remove` | `route` and `slot`. Restore the native state with `edit.undo` |
| `console.panner` | `route` and `mode` (`balance` or `stereo`) for a compatible stereo strip. Read the current mode from `stereo_mode` |
| `console.width` | `route` and `value` from −1 to +1. Negative width swaps the channels. Both edges given by `pan ± abs(width)/2` must stay within 0…1 |
| `console.mix_store` / `console.mix_rename` | `slot` from 1 to 8, `name` (a nonempty string of up to 128 UTF-8 bytes). Save the entire mix, overwriting the slot, or rename an existing scene. The session stores native `MixerScenes` |
| `console.mix_recall` | `slot` from 1 to 8, `routes` (unique channel IDs). An empty array `[]` recalls the scene for all channels. Recall leaves recording, monitoring, automated controls and linked controls unchanged. The `last` index identifies the most recent recall or save. It does not guarantee that all parameters match |
| `console.mix_clear` | `slot` from 1 to 8. Clear an occupied slot while keeping the current levels. Scene edits support `edit.undo` / `edit.redo`. Use the separate `music.scene` command to launch clips |
| `console.gain` / `console.pan` | `route`, `value`. For the fader, 1 means 0 dB and `max` gives the upper limit. Pan ranges from 0 to 1 subject to the width setting. Check `pan_writable` and `width_writable` |
| `export.loudness` | Requires a stereo master and a stopped transport. Measure the interval [`start`, `end`) in samples. Like export, this saves edits to the working copy before starting. It creates no audio file. Check `session.status.export` for status and use `export.cancel` to stop |
| `export.analysis` | Returns the last successful report until the next job starts. `report.measurement` contains `sample_dbfs`, `true_dbtp`, `integrated_lufs`, `short_lufs`, `momentary_lufs`, `range_lu` and the original `output_db`. `graph` contains evenly spaced I/S/M triples in LUFS across the interval. Missing data is null. When the session changes, `current=false` indicates that you should measure again |
| `console.master_volume` | Set the dedicated stereo output control `db` to an absolute level from −40 to +40 dB. Stop the transport and disarm recording first. Applies only when `console.snapshot.output_post=true`. Read the current level from `output_db`. Undo with `edit.undo` |
| `export.start` | Requires a stopped session. Saves edits to the working copy. Pass `start` and `end` in samples for the interval [start, end), `format` (wav, bwf, flac, aiff, caf, w64), `bits` 16 / 24 / 32 (float), `dither` (TPDF for 16 / 24), `normalize` and `peak` from −60 to 0 dBFS, `label` (up to 96 bytes, no path separators) and `routes` (an empty array for the master or up to 32 unique strip IDs for stems). FLAC supports integers only. Output uses the session sample rate. Files go into a new folder under `export`. A number is appended if the name is taken |
| `export.smf` | `start`, `end`, `routes` and `label` follow the rules for `export.midi`. Both `smf_type` (0 or 1) and `ppqn` (24…32767) are required. The result is a single file with the current session’s tempo and meter. SMF 1 preserves output order after the first track containing the tempo map. SMF 0 merges channels without renumbering them. Simultaneous events follow the order in `routes`. For tempo ramps and BBT markers, use `export.midi`. |
| `export.midi` | `start`, `end` and `label` follow the rules for export.start. The required `routes` array takes 1…32 distinct IDs, each with a single MIDI output. Each strip produces a separate .mid file containing the processed events. Read the result from `session.status.export` with `format` set to midi and `bits` set to 0. Cancel with export.cancel |
| `export.cancel` | No arguments. Cancel a batch before publication. `session.status.export` is null or an object containing `state` (running / finished / cancelled / failed), `start`, `done`, `total`, `post`, `folder`, `files` and `reason`. Starting a new export keeps earlier files. Session editing is unavailable during export |
| `transport.punch` | `in_enabled,out_enabled` independently enable punch-in and punch-out. The markers must already exist and the session must be stopped. See `music.snapshot.punch_in,punch_out`. In `session.status`, `recording` covers the entire take started locally, while `capturing` indicates when the transport is actively recording. Neither MCP nor Lua provides a command to start recording |
| `transport.set_loop`, `transport.set_punch` | `start,end` set separate Ardour markers in samples while the transport is stopped. In `music.snapshot`, the corresponding fields are `cycle,punch_range`. Setting boundaries does not enable recording |
| `transport.loop` | `enabled=true` starts loop playback for a loop at least one block long. With `false`, playback continues outside the loop |
| `transport.shuttle` | `speed` sets a signed speed factor from −2 to −1/16 or from 1/16 to 2. Zero stops playback. Applies only to linear playback. Read the actual speed from `session.status.speed` and the shuttle control state from `workspace.status.shuttle`. Normal playback starts at the original speed. |
| `transport.play_range` | `start,end` plays a single interval [start,end) |
| `transport.preroll` | Set `lead` to half, one, two, five, bar or bars. Start playback 0.5, 1, 2 or 5 seconds or 1 or 2 bars before the playhead and return to the original position on stop. Requires a stopped transport with no active loop or range. The microphone stays off. |
| `transport.play_from` | Start playback at `frame` and return on stop. If already playing, stop and move the playhead to `frame` |
| `transport.auto_return`, `transport.metronome` | `enabled`. The first setting persists in the session and the second applies to the current process. `session.status.analysis` exposes `loop_play,range_play,auto_return,click` |
| `transport.panic` | No arguments. Use the native panic function to silence stuck MIDI notes |
| `transport.monitor` | `choice` sets the session-wide monitoring mask. Use 0 for automatic, 1 for input, 2 for disk or 3 for both. An explicit track setting takes precedence. Read it from `session.status.session_monitor`. Undo with `edit.undo` |
| `transport.auto_input` | `enabled` changes native automatic input monitoring. The `session.status.auto_input` setting is independent of `auto_play`, which controls playback after a locate |
| `console.monitor` | `route`, `choice` (0 automatic, 1 input, 2 disk, 3 both), `scope` (normal, single, inverse, selection, all), `routes` (for selection only, 1 to 256 distinct track IDs including route, otherwise an empty array). In `console.snapshot`, `monitor`, `monitor_writable` and `monitor_state` reflect the last update. For live status during recording and playback, look up the ID in `session.status.analysis.monitoring`. This command does not connect ports |
| `console.mute_point` | `route`, `point` (pre, post, listen, main, surround), `enabled`. In the snapshot, `mute_points` contains the corresponding bits 1 / 2 / 4 / 8 / 16 |
| `console.switch` | `route`, `control` (mute or solo), `enabled`, `scope` (normal, single, inverse, selection, all, exclusive), `routes` (for selection, 1 to 256 distinct IDs including route, otherwise an empty array). The exclusive scope applies only to solo with enabled=true. The all scope skips the master. In the snapshot, `implicit_solo` and `implicit_mute` account for indirect effects |
| `console.mute` / `console.solo` | `route`, `enabled`. The master cannot be soloed |
| `console.safe` / `console.isolate` | `route`, `enabled`. Protect the solo state against toggling or isolate the channel from soloing on other channels, respectively. Check `can_solo` |
| `console.polarity` | `route`, `enabled` and a zero-based `channel` within the current strip’s `polarity` array |
| `console.enable` | `route`, `slot`, `enabled`. Pass false to bypass the processor |
| `workspace.record_lead` | Choose `lead` from the same set of values. This changes `layout.record_lead` for local pre-roll commands. During recording, `session.status.analysis.record_lead` shows the actual lead time in samples and `count_in_remaining` shows the remaining musical count-in. Only the UI can start or reset recording. |
| `workspace.record_targets` | `tracks` is an ordered array of unique IDs. An empty list clears the selection. A group take requires connected inputs and supports up to 8 audio channels and 1 MIDI track. Selecting targets does not start recording. In `workspace.status`, `record_targets` lists the tracks and `record_target` identifies the first one. During group recording, `capture_tracks` contains [ID, input count] pairs in preview channel order, with zero inputs listed for MIDI. |
| `workspace.record_target` | Set `route` to the ID of an available mono track, a track with 2–8 connected audio inputs (one external source per input), a MIDI track with a connected input, or `""` to put the next audio take on a new track. The selection is temporary. Start recording only from the local UI. `console.snapshot` reports `midi_track`, `recordable` and `record_safe`. In `workspace.status.capture_wave.channels`, each audio input in turn shows the preview’s `start`, `end`, `skip` and `missed` in samples, independently of the actual recording. During MIDI recording, `workspace.status.midi_take` contains the ID. The `midi_preview` field shows the counts of displayed and held notes, the pass number, the number of notes evicted from the preview and up to 16 recent entries in the form `[начало в сэмплах, конец или null, высота, канал с нуля]` (start in samples, end or null, pitch, zero-based channel). After stopping, read `music.snapshot.clips` for `region_name`, the track’s `name` and saved notes in ticks. |
| `console.record_safe` | `route`, `enabled`. Set record protection for a track while the transport is stopped. |
| `transport.record_mode` | Set `mode` to `layered` (the top take covers earlier takes), `sound_on_sound` (sum the takes) or `replace` (replace a section on a single MIDI track without looping). Switch back to layered or sound-on-sound mode for group, audio or loop recording. This command does not start recording. |
| `workspace.automation` | `route`, `mode`. Choose `existing` (lanes with points), `all` (all available lanes) or `hide`. This takes one step in the view history. The track’s independent gain lane is controlled separately |
| `workspace.fx_lane` | `route`, `slot`, `index`, `enabled`. Show or hide a lane below the channel. For `slot.kind=fader`, the indices are 0 Fader («Фейдер»), 1 Trim, 2 Mute, 3 pan and 4 width. For an internal `send`, index 0 controls the level. Use only parameters listed in `slot.controls` with a nonempty `automation` object. The same `console.curve_*` commands apply to them. For the fader, this is the same curve that `automation.snapshot` reports on an audio track. Pass a slider position of 0…1 to `console.curve_point` and linear gain to `automation.point`. The top of the pan lane corresponds to hard left. Pannable links the automation read modes of the axes. See `workspace.status.lanes[route].automation` for open lanes and `workspace.history` for view history |
| `workspace.follow_knob` | `enabled`. Open a temporary lane when you touch a control in GPUI. Check `workspace.status.layout.follow_knob`. This leaves the recording state unchanged. |
| `workspace.touch_knob` | `route, slot, index`. Move the control to the top of the recent list and show its lane if automatic display is enabled. The value, curve and playback mode stay unchanged. `workspace.status.touched` holds up to 32 addresses with the fields `label, effect, temporary, pinned`. Only one lane can be temporary. It appears in `lanes` when queried but is never saved to the file. |
| `workspace.pin_edited` | `enabled`. Pin the temporary lane when a point edit is confirmed. Off by default. During plugin automation recording, `workspace.status.pass_preview_points` shows the total number of preview points. After stopping, use `console.snapshot` to read the result. |
| `console.curve_values` | `route`, `slot` and `index` identify the parameter. `first`, `last` and `from` are positions of existing points in session samples. Both endpoints are included. All points in the interval move by `at−from`. With `write=true`, the command sets them to `value` in the controller’s **native units**. With `write=false`, pass 0 to preserve their values. Point order must stay the same. |
| `console.curve_point` | Pass `route`, `slot` and `index`. Specify `from` and `at` in samples and set `value` from 0 to 1. Equal positions create or replace a point. To move a point, use its actual `from` position after tempo-based rounding |
| `console.curve_range` | Use the same address and `value`, with `start` and `end` in samples and `ramp_ms` in the range 0…5000. A plateau replaces the interior points. Each transition takes at least one tick of the time scale |
| `console.curve_remove` | `route`, `slot`, `index`, `from`. Removing the last point switches the lane to manual mode |
| `console.curve_mode` | `route`, `slot`, `index` and `mode` set to `manual`, `play` or `clear`. Edit curves with the transport stopped. Undo with `edit.undo`. In `console.snapshot`, the parameter’s `automation` field contains `play`, `beats`, `step` and `points` as [sample, normalized position, plugin value]. A value of `null` means the lane is unavailable |
| `workspace.status.plugin_picker` (field) | The current `query`, `count`, zero-based index of the selected row and `uri`. Returns null when the plugin picker is closed. |
| `workspace.status.ui_frames` (field) | Up to 120 recent measurements for each action — `clip`, `scrub`, `rolling` and `zoom`. The `frames` and `events` counters track frames and processed pointer or zoom events. `build_ms` measures the time from entry into render to the last scene element. `interval_ms` measures the time between the starts of consecutive frames for the same action, excluding pauses of 250 ms or longer. Values are [median, 95th percentile] pairs or null if data is insufficient. GPU time and the moment of presentation on screen are measured separately. |
| `workspace.status.waveform_reuse` (field) | In the `workspace.status` result, `exact` counts reuse of exact cached peaks and `preview` counts temporary substitutions from a wider view. Never use a temporary view for measurements. `waveform_jobs` counts requests for background computation. |
| `workspace.metering` | All fields are required. `hold_ms` 0/1600/4000/8000, `falloff_tenths` 0/66/86/120/133/200/320 (tenths of a dB per second), `lineup` and `din` −24/−20/−18/−15, `vu` −2/0/4/8, `threshold_tenths` from −100 to 0. For new objects, select the `master`, `track` and `bus` types from console.meter_type. Read the state from workspace.status.metering. Remove the internal fields pending and error before sending it back. See workspace.history for history |
| `clip.loudness` | `tracks`, `regions` and `ranges` follow the spectrum rules below. Each requested range on each track yields a separate result, up to 8 in total. Mono or stereo. With `graphs:false`, the result includes the name, sample boundaries, channel count and levels. `integrated_source` identifies the source of `integrated_lufs`. Ardour’s result (`ardour`) takes priority. If unavailable, the bundled host checks the same samples with the Rust meter (`radour`) using a full 400 ms window. Both fields are `null` for silence and segments that are too short. `true_peak_source` identifies the source of `true_dbtp`. If the Ardour meter reports no peak or a peak below `sample_dbfs`, Radour supplies the result and completes interpolation at the range boundary. The source is `null` if no measurement is available. The `range_lu` reading has a corresponding `range_source`. Radour computes the range for short segments with fewer than 20 half-second Vamp observations, missing results or a zero result with fewer than 20 visible observations. Vamp omits the outermost histogram bins on export, so the last case may recalculate a genuine zero. Without a full three-second window that passes the gate, Radour returns `null`. With graphs set to `true`, the response also includes 800 signed min/max pairs per channel in `peaks`, true-peak column indices in `overs`, a histogram and an 800×200 `spectrum_hex` image in rows from top to bottom. Each point uses two hexadecimal digits, with 00 at the −120 dB floor and ff at 0 dB. `freq_y` gives the vertical positions for 50, 100, 500, 1000, 5000 and 10000 Hz. |
| `workspace.loudness_view` | `visible`, `refresh`, `tab` (0…7), `logarithmic`, `rectified`. After opening the view, wait for `workspace.status.loudness_view.visible && !busy` and check `error` and `stale`. The entries in `rows` contain `levels` and `checks` (−1 below, 0 within limits, 1 above, null if data is insufficient). F5 measures the current selection again. |
| `clip.spectrum` | `tracks` (1…8 audio track IDs), `regions` (up to 8 IDs) and `ranges` (up to 32 ordered, non-overlapping sample intervals with exclusive ends). Populate exactly one of the last two lists. The response contains revision, rate, size, analyzer and rows with the fields track, region, name, windows, min, mean and max. The bundled host uses Rust (`radour`). A separate build without the analysis library still uses `ardour`. The frequency of zero-based bin k is k × rate / size. Values are in tenths of a dB before proportional correction |
| `workspace.spectral_view` | `visible`, `refresh`, `fit`, `bands`, `pink` and `hidden` (zero-based indices of hidden curves). Opening the view for the first time or requesting a refresh triggers analysis of the current selection. Check busy, error, generation and stale in workspace.status.spectral_view |
| `workspace.rta` | `visible`, `routes` (0…7 distinct IDs of strips carrying audio, with the master added automatically and up to 16 channels in total), `speed` rapid/fast/moderate/slow/noise, `warp` bark/medium/high and `pause`. Freezing the display requires a ready frame with the same settings. See workspace.status.rta for the actual window state, pending, ready, error and the sequence number seq |
| `workspace.rta_frame` | No parameters. If a frame is available, returns the sequence number seq, the pause flag, the frequency array hz and a tenths object keyed by strip ID. Its values are levels in tenths of a dB with pink noise correction. This scale is unsuitable for measuring dBFS peaks |
| `console.keyboard_link` | `route`, `channel` (zero-based input), `enabled`. Connect or disconnect the virtual keyboard’s internal port. Supports undo. Stop the transport and release all notes and the pedal first. |
| `workspace.keyboard` | `visible`, `channel` 1…16, `octave` −1…7, `span` 2…11, `velocity` 1…127, `transpose` −12…12. Enable monitoring and connections separately. Read the state, sounding notes and internal connections [strip ID, zero-based input number] from `workspace.status.keyboard`. |
| `workspace.key` | `note` 0…127 before transposition, `velocity` 1…127 for a press or 0 for release. Plays live without inserting notes into regions. |
| `workspace.key_control`, `workspace.key_panic` | For the first command, use `controller` 0…127 and `value` 0…127, or the special controller number 128 for pitch bend with a value of 0…16383. The second command takes no arguments, releases notes and resets controllers. |
| `workspace.midi_log` | `visible`, `route` (an empty string for the keyboard), `input`, `channel` (zero-based port), `enabled`, `decimal`, `delta`, `follow`, `lines` (20…2000). Changing the port clears the list. Read the state from `workspace.status.midi_log`. |
| `workspace.midi_view` | Filter the open log. Set `kind` to `all`, `notes`, `cc`, `pressure`, `pitch`, `program`, `sysex` or `system`. Set the MIDI `channel` to 0 through 15 or −1 for all channels. For `sysex` and `system`, pass −1. The `workspace.status().midi_log` snapshot shows `kind`, `midi_channel`, the visible event count `shown` and the total size `count`. Recording, playback and `workspace.midi_events` retain all events regardless of the filter. |
| `workspace.midi_events`, `workspace.midi_clear` | No parameters. The first command returns events from the open log in arrival order [engine clock sample, message length, up to the first 256 bytes, up to 16 with the older host]. The dropped field counts events lost when the ring buffer overflowed. The second command clears the log. |
| `workspace.recorder` | On the `recorder` page, set `filter` (all, audio, midi) and the input `index` (starting at 0). Pass 0 for all. `compact` collapses the level history. `journal` opens the cue list if subtitles are available and the window is wide enough |
| `workspace.input_levels` | While F9 is open, returns the update number `frame`, the estimate `remaining_seconds` or null, visible track IDs in `tracks` and audio and MIDI inputs by index. Each entry includes `ready`, the connected track count and a filter flag. Audio entries include `db` and `peak_db`. MIDI entries include a 17-bit `activity` mask. With `ready=true` and `db=null`, the level is below the threshold. Physical port names and samples are omitted |
| `workspace.reset_inputs` | Reset input peaks on F9 without changing the history |
| `workspace.plugin_response` | `route`, `slot`, `visible`, `phase`, `range_db` (6, 12, 15, 24, 36, 64), `signal` (off, ratio, input, output, input40, output40). Expand or collapse frequency analysis in the host controls. Only one instance can be active. Session history stays unchanged. Check workspace.status.plugin_response for status. |
| `workspace.response_frame` | `route`, `slot`. Returns the latest frame from the open analyzer. When ready, the fields are rate (Hz), latency (samples), enabled, impulse (Hz, dB, degrees) and live (Hz, input and output dB). Frequencies correspond to graph columns. The live data excludes the +40 dB display adjustment. The array is empty when capture is off or no data is ready yet. This call does not start audio capture or return PCM. |
| `workspace.plugin_load` | `visible`, `sort` (route, peak, mean). Shows DSP timing for individual inserts. Sort by strip or by peak or mean processing time in ascending order. `workspace.status.plugin_load` reports the state, including ready, paused, sequence and resets. |
| `workspace.load_frame` | Returns the latest complete measurement while the window is open, with cycle_us, sequence and rows. Each row contains route, track, slot, name, enabled and us. The us field gives the minimum, maximum, mean and standard deviation in microseconds, or null if there are too few samples. |
| `workspace.reset_load` | Set `slot` to an insert ID or pass an empty string to reset all readings. The reset is asynchronous and leaves the undo history unchanged. |
| `workspace.window` | `name` (clock, transport or locations), `visible`. Shows or hides a separate floating window. Check `workspace.status.windows[name]`. Wait for visible to match the requested state and pending=false before sending gestures. Opening the window does not start the transport. |
| `workspace.big_clock` | `mode` (timecode, bbt, minutes, seconds, samples). Sets the big clock’s display mode independently. While the clock is open, read its value from `workspace.status.windows.clock.text`. |
| `session.option` → `music.snapshot().properties.meterbridge` | For the Alt+B meter bridge, use `bridge_midi`, `bridge_busses`, `bridge_master`, `bridge_rec`, `bridge_mute`, `bridge_solo`, `bridge_monitor`, `bridge_fader` and `bridge_name`. The response omits the `bridge_` prefix. These settings control which elements appear in the separate window. The switches and controls use the existing mixer commands. |
| `workspace.meterbridge` | `visible` opens or closes the separate meter bridge. In `workspace.status.meterbridge`, `visible` reports the actual state and `pending` indicates that the window is still opening or closing. Inputs and record arming stay unchanged. |
| `workspace.connections` | `enabled`, `sources`, `targets`, `row`, `column`. Opens or closes the matrix and selects a cell using zero-based indices. Use 0 for an empty axis. The available banks are `tracks`, `buses`, `devices` and `apps`. At least one axis must be internal. `workspace.status.connections` includes `sources_list`, `targets_list`, the indices and `connected` (null for an unavailable pair). This command changes only the view. Use `console.patch` for internal connections. External connections are managed locally. |
| `workspace.midi_connections` | Takes the same fields as `workspace.connections` and shows only MIDI ports. The resulting `connections.midi` is true for the MIDI matrix and false for the audio matrix. |
| `workspace.editor_view` | `slot` from 1 to 12 and `action` set to `save`, `recall` or `clear`. The `editor_views` field in `workspace.status` lists occupied slots with their start, span and top track. Recalling a view leaves the transport in place. Ctrl+Alt+Z and `workspace.history` restore the previous view. The `summary` and `vertical_summary` parameters of `workspace.panel` enable independent overviews at the bottom and on the right. |
| `workspace.summary_height` | `height` from 21 to 240 logical pixels. The overview temporarily shrinks in a small window. After rendering, `summary` in `workspace.status` reports the actual bounds as `[x,y,ширина,высота]` (x, y, width, height), or `null` if the overview is hidden. |
| `workspace.mini_timeline` | `seconds` sets the navigation timeline around the playhead to 30, 60, 120, 300, 600 or 1200 seconds without affecting the transport or editor zoom. Read the current value from `workspace.status.layout.mini_seconds`. |
| `workspace.zoom_focus` | `mode` accepts `left`, `right`, `center`, `playhead`, `mouse` or `edit`. Sets the zoom anchor in `layout.zoom_focus`. |
| `workspace.navigate` | `action` accepts `in`, `out`, `all`, `selection`, `toggle`, `up`, `down`, `forward`, `back`, `screen_forward` or `screen_back`. The last two scroll by a full screen width. `forward` and `back` scroll by three quarters of a screen. Scrolling leaves the transport in place. `selection` requires selected regions or a time range. After rendering, check `start`, `span`, `previous_zoom`, `scroll_row` and `scroll_offset` in `workspace.status`. |
| `workspace.find_route` | `query`, `row`, `action`. Use `search` to match part of a track or bus name, starting at row zero. `workspace.status.finder` returns the search string, index and ordered IDs in `matches`. Use `reveal` to show the indexed match in the editor and unhide its strip if necessary. Selection and transport stay unchanged. `cancel` closes the search. |
| `workspace.track_layout` | `mode` accepts `grow`, `shrink`, `reset`, `fit` or `hide`. Adjust or reset the height of selected tracks, fit them in the editor or hide them in one step. Read the state from `workspace.status.lanes` and undo via `workspace.history`. |
| `workspace.editor_mode` | `uri`, `mode`. With an empty URI, choose `native` or `generic` as the editor to open when double-clicking inserts. For a specific bundled LV2 plugin, you can also choose `default` to remove its override. `workspace.status.editor_mode` returns `default`, a URI-keyed `overrides` dictionary and `external_enabled` (whether the client allows external windows). Undo via `workspace.history`. Open windows stay open. |
| `workspace.plugin_manager` | `enabled`, `query` (0…96), `filter` set to `all`, `favorites`, `hidden`, `used`, `native`, `generic` or `sidechain`. Opens, filters or closes the table of available LV2 plugins. `workspace.status.plugin_manager.results` returns the URI, support for a separate window, category and number of inserts on strips, excluding region inserts. |
| `workspace.hidden_plugin` | `uri`, `enabled`. Controls whether the effect appears when adding inserts to tracks, buses and regions. Hiding a plugin removes its star. Adding it to favorites makes it visible again. Undo via `workspace.history`. The `workspace.status.hidden_plugins` array contains URIs. Existing instances, access through `console.insert` and the signal remain unchanged. |
| `workspace.inline_controls` | `route`, `slot`, `display`, `ports`. Shows selected controls on the channel strip. Pass up to 512 unique input port indices from `console.snapshot`. Enable the graph separately. `display=true, ports=[]` restores the original view. Read the state from `workspace.status.lanes[route].inserts[slot]` and undo via `workspace.history`. In `console.snapshot`, `inline_display` indicates whether an insert supports an inline graph. `workspace.status.inline_updates` reports the number of visible graphs (`visible`), cache size (`cached`), request count (`requests`), frames received (`frames`), bytes received including Base64 encoding (`bytes`) and pixel data size (`bgra_bytes`). The internal `console.inline` request updates up to three visible inserts at a time. Pixel data stays inside the application. |
| `workspace.native_editor` | `route`, `slot`, `enabled`. Opens or closes a separate X11 window for an existing insert (LSP, Calf or EQ10Q LV2, or indexed RNNoise and LSP VST3 plugins). `workspace.status.native_editors` lists separate windows with `route`, `slot`, `uri` and `ready`. `workspace.status.native_editor` identifies the most recently requested window that is still open. Repeating the request raises the window. `enabled:false` closes only that insert’s editor. `meter_packets` counts updates sent. `ports` holds the latest port number and value pairs for outputs and automated inputs. For LSP LV2, `graph_packets` counts meshes received by the editor itself. For LSP VST3, it counts both Mesh and Meters. `skipped_packets` counts forwarding failures in GPUI and excludes updates coalesced by the host. Intermediate results for the same graph between updates are discarded before transmission. Native windows and generic panels share a limit of eight editors. Input edits use `console.values` and the shared undo history. |
| `workspace.plugin` | `route`, `slot`, `enabled`, `query`. Opens or closes the generic panel for a specific instance. An empty string clears the filter. `workspace.status.plugins` lists all panels from back to front, each with its own `route`, `slot`, `query`, `position` (coordinates before clamping to screen bounds), `ports`, `editing` and `presets`. The frontmost panel is also available in `workspace.status.plugin`. Panels and external windows share a limit of 8 editors. Switching editor types affects only the specified insert. |
| `console.value` | `route`, `slot`, `index`, `value` in the port’s own units. Check `min`, `max`, `integer`, `toggle` and `writable`. Pass `normal` to reset the value. Read the formatted label from `display`. Undo via `edit.undo`. |
| `console.presets` | `route`, `slot`. Lists bundled and profile presets for the insert. `active` means all listed input port values match. `user` identifies user presets. `writable`, `undo` and `redo` refer to the profile’s preset library for this URI. |
| `console.preset` | `route`, `slot`, `action`, `name`, `new_name`. When `apply` changes values, it creates one `edit.undo` step. The `save`, `update`, `rename` and `delete` actions write presets to the profile. `undo` and `redo` affect only the profile library for this URI. Names can contain up to 64 characters. Supply a new name only for `rename`. Pass empty strings for unused string fields. |
| `console.values` | `route`, `slot`, `indices`, `values`. Pass parallel lists of 1 to 512 ports and their numeric values. Input port indices must be unique. An invalid value or protected automation causes the entire edit to fail. The batch creates one undo step. In `console.snapshot`, `meters` lists output port names and limits. For the open panel, `workspace.status.plugin.ports` reports their current readings. |
| `console.parameter` | `route`, `slot`, `index` from the `controls` list, `value` from 0 to 1 on the UI scale. The current value on this scale is returned as `unit`. |
| `console.group` | Set `group` to an empty string to create a group or to an existing ID to edit one. Supply the complete `tracks` list, `name`, `rgb` and the booleans `active`, `gain`, `relative`, `mute`, `solo`, `select` and `color`. Stop the transport before changing membership. A strip can belong to only one group. See `console.snapshot.groups` for the list. |
| `console.vca_create` | `name` (for example, `VCA %n`), `count` 1…16. Adds VCAs without signal ports while the transport is stopped. `console.snapshot.vcas` lists each VCA’s number, ID such as `vca:1`, effective linear gain, local and inherited switch states and direct members in `members`. |
| `console.vca_assign` | `route` is the ID of a track, bus or child VCA. `number` identifies the parent VCA and `enabled` assigns or unassigns it. Use `number=0, enabled=false` to clear all assignments. An additional path through another VCA applies gain again. Cycles are prohibited. |
| `console.vca_gain` | `number`, `value`. Set the VCA master’s effective linear gain, including the contribution of its parents. A value of 1 gives 0 dB. |
| `console.vca_mute`, `console.vca_solo` | `number`, `enabled`. Control the VCA master’s own mute and solo switches. |
| `console.vca_rename`, `console.vca_remove` | `number`. Renaming also requires `name`. Removal requires a stopped transport and `removable=true`. Undo restores the VCA number and control IDs. |
| `console.ungroup` | `group` is the group ID. Dissolves the group while the transport is stopped, preserving tracks and settings. Groups with subgroups or VCAs are protected. |
| `console.reorder` | `tracks` contains 1 to 256 distinct IDs, which may include buses. For `mode` = `up` or `down`, move one position and pass an empty string for `target`. For `before` and `after`, set `target` to another strip’s ID. The selected tracks retain their relative order in the session. The master stays fixed. |
| `console.color` | `route`, `rgb`. Supply an integer from 0 to 16777215 with no alpha channel. |
| `console.comment` | `route`, `text`. Up to 16384 bytes of UTF-8 text. Tabs and LF line breaks are allowed. An empty string clears the comment. |
| `console.rename` | `route`, `name`. Sets a new name for a track or bus. |
| `console.midi_patch` | `route`, `out`, `target`, `in`, `enabled`. MIDI port indices start at zero and are independent of audio port numbers. `console.snapshot` returns `midi_inputs`, `midi_outputs` and internal connections in `midi_patch`. Self-connections and cycles are prohibited. |
| `console.patch_bank` | A group of `count` consecutive connections (1–32) from `route`, `out` to `target`, `in`. Set `type` to `audio` or `midi`. When `mode` is `add` or `remove`, pass an empty string for `old_target` and set `old_in=0`. For `replace`, specify the previous strip and its first input index. Other parallel connections stay intact. Works during playback and creates one undo step. |
| `console.patch` | `route` and `out` specify the source. `target` and `in` specify the destination. Indices start at zero. `enabled` connects or disconnects the pair. The source strip’s `patch` lists current internal connections as `[out,target,in]` triples. External ports are accessible only from the local window. |
| `workspace.favorite` | `uri`, `enabled`. Adds or removes a favorite in the UI. Read `workspace.status.favorites` and undo via `workspace.history`. |
| `console.pin` | `route`, `slot`, `instance`, `path`, `pin`, `channel`, `enabled`. Indices start at zero. For `in`, the pin receives a strip input. Sidechain inputs follow the main inputs. For `out`, the pin feeds a strip output. For `thru`, set `instance=0`, `pin` to the output and `channel` to the input. Each output has one source. |
| `console.scene_link` | Connects the internal `Scene out` to a MIDI input on strip `route` when `enabled=true` or disconnects it when `false`. Here `channel` is the zero-based input port index. Stop the transport first. `console.snapshot().strips[].scene_inputs` lists connected inputs. Monitoring and external connections stay unchanged. |
| `console.midi_chase` | `route`, `enabled`. With the transport stopped, allow the MIDI track to send a new Note On when the playhead jumps into the middle of a note. Disarm the track and release the keys. In `console.snapshot.strips[].midi_chase`, `enabled` is saved in the session and `available` reports the engine’s read-only global permission. Move the playhead to apply the change. |
| `console.midi_filter` | Filters MIDI track channels before recording (input) or when playing clips into the instrument (playback). Pass route, source, mode and mask. Bits 0…15 correspond to channels 1…16. Mode all takes 65535, filter passes the selected channels (0 blocks all), and force remaps events to the single channel whose bit is set. Stop the transport, disarm the track and release the keys. Both settings appear in the strip’s midi_filter field. |
| `console.instrument` | Replaces the built-in instrument on a MIDI track while the transport is stopped. Specify `route`, `slot`, `instrument` and `outputs`. Use 16 for `octet` and 2 for `reasonable`. The first pair stays connected. Before switching to stereo, disconnect outputs 3–16. A manual pin map on the next insert or any sends block replacement. The change takes one Undo step. |
| `console.soundfont` | Requires the corresponding capability in `hello.ops`. Pass `route`, the current `slot` and `file`, for example `Lab.sf2` from `music.snapshot.soundfonts`. Supply only a file name of up to 200 bytes from the private session’s `Import` folder. With the transport stopped, ACE Fluid Synth replaces the Reasonable or Fluid stereo instrument. If the pin map is manual, restore the default mapping first. Before the next command, read the new slot `id` from `console.snapshot`. The `soundfont` field stores the bank name. `soundfont_missing` warns that the copy is missing. To replace it, repeat this command or call `console.instrument` with `instrument="reasonable"` and `outputs=2`. Use `controls`, `console.value` and `console.parameter` for instrument parameters. |
| `console.pin_wire` | Takes the fields of `console.pin` plus a required `type` of `audio` or `midi`. Each type has its own indices, including on instruments. Enabling an output pin disconnects the previous source for that output. The implicit MIDI thru connection 0 → 0 is protected. |
| `console.pin_map` | Replaces all connections of one type in a single undo step. Pass `route`, `slot`, `type`, the current number of `instances`, the `incoming` and `outgoing` arrays for each instance in local pin order, and `thru` in strip output order. Channels start at zero. Use −1 for an unassigned entry. The other type stays unchanged. An incorrect array length, unavailable buffer, occupied output or outdated host causes the command to fail. |
| `console.pin_count` | `route`, `slot`, `count`. Zero restores automatic configuration. Values from 1…64 enable manual mode. Each insert supports a combined total of up to 512 audio and MIDI pins. The layout must be compatible with both the route and the plugin. |
| `console.pin_memory` | Fields are route, slot, bank (0–2) and mode (store, replace, recall, erase). With the transport stopped, save both maps, the instance count and the manual configuration setting. Explicitly specify replace to overwrite an occupied bank. Read each bank’s state from pins.memory. Incompatible inputs, outputs or detectors block recall. The snapshot excludes hardware connections, sends and processing parameters. |
| `console.pin_default` | `route`, `slot`. Restores the default wiring and keeps the current instance count. |
| console.pan_bypass | route, enabled. With the transport stopped, bypass the panner for direct 1:1 routing when the input and output widths match (3–32 channels). The strip reports the state in pan_bypass. |
| `console.output_count` | With the transport stopped, increase or decrease an audio strip’s output count by one. Pass route and count (new width, 1–32). Requires flexible I/O. A new output starts unconnected. Removal is blocked if the output has an active connection or a saved destination, or if there are too few channels after the last processor. |
| `console.strict_io` | With the transport stopped, toggle Strict I/O for the entire strip. Pass route and enabled. Requires automatically configured mono or stereo effects without manual connections, instruments or sidechains. The strip output and master input must both be stereo. Every pins.strict field reflects the setting. |
| `console.pin_ports` | With the transport stopped, increase or decrease the number of sidechain audio inputs by one. Pass route, slot and count. The new count must be between 1 and 64. You cannot remove a port in use or a port with a saved label. |
| `console.pin_sidechain` | `route`, `slot`, `enabled`. Adds the default sidechain ports or removes them once all sources are disconnected. |
| `console.pin_key` | `route`, `slot`, `source`. For a single automatically configured instance with one or two audio detector inputs, adds a sidechain and a separate pre-fader send to each sidechain port. All audio channels of each send are summed into the corresponding input. The operation fails if any port is occupied, the wiring is manual or the connection would create feedback. Detector settings stay unchanged. Undo restores the previous mapping and sidechain state. |
| `console.pin_mix` | With the transport stopped, add a send from another strip to an input that already has one or more sends. Takes the same fields as `console.pin_send`. Duplicate sources and inputs with direct or external connections are rejected. `pins.external_count` reports the number of external connections. Names and controls are available only locally. |
| `console.pin_send` | `route`, `slot` and `in` identify a free sidechain input on the receiving strip. `source` identifies the track that sends all its audio channels pre-fader. `pins.keys[in]` contains the source and send IDs as a pair. Use `console.send_*` on the source strip to adjust level or position, bypass the send or remove it. |
| `console.pin_patch` | Pass `route`, `slot` and `in` for the receiver, `source` and `out` for the sender, and `enabled`. Connects a route output directly to a sidechain input. `pins.sc[in]` lists current sender/output pairs. The `in` index starts at zero within the sidechain. |
| `console.alias` | `route`, `slot`, `name`. Sets the instance label in the project. An empty string resets it. Read `alias` alongside the original `name` and `uri`. Undo via `edit.undo`. |
| `console.insert` | `route`, `uri` from `console.snapshot.effects` (for example, `urn:ardour:a-eq`), `post`. True inserts the effect after the fader and false inserts it before the fader. |
| `console.clone` | Pass the destination strip’s `route`, the source effect’s `slot` and `post`. Copies values, time domain, automation points and automation mode to an independent instance. |
| `console.remove` | `route`, `slot`. Removes an effect without a sidechain and preserves its state for undo. |
| `console.insert_chain` | `route`, `uris` from `console.snapshot.effects`, `target`. Inserts 1…16 effects in the specified order before the processor with this ID or at the end of the strip (`end`). Repeated entries are allowed. Stop the transport first. The operation creates one revision. Undo via `edit.undo`. The draft appears in `workspace.status.plugin_picker` with `uris`, `selected`, `post` and `pending`. |
| `console.insert_at` | `route`, `uri` from the catalog, `target`. Inserts the effect before the specified insert or fader by ID. Use `end` for the end of the chain. |
| `console.clone_at` | Pass the destination strip’s `route`, the source effect’s `slot` and `target`. Copies parameters and automation to a new insert before the target or at the end of the chain. |
| `console.place` | `route`, `slot`, `target`. Moves the effect before the target or to the end in one step, preserving its ID. Only compatible effects and the fader may lie between the old and new positions. |
| `console.move` | `route`, `slot`, `before`. True moves the effect one position toward the start of the chain and false moves it one position toward the end. Stop the transport first. |

The `session.status` and `workspace.status` responses include the engine snapshot’s `revision`. Before sending a gesture that depends on an edit, wait for the window to report the revision returned by that edit. Timing settings are in `workspace.status.layout.timing`. The [reference.lua](../../tools/lab/engine/reference.lua) example sets up the Studio view.

Run `./run.sh --gpui --cut --mcp` to open a ready-made sequence. Read-only mode provides access to `video.snapshot`. Supply custom media paths locally at launch. To test with Lua, run `./run.sh --gpui --cut --lua монтаж.lua` with the following file.

```lua
local before = daw.video.snapshot({})
daw.transport.seek({frame=before.rate})
daw.video.step({forward=true})
local split = daw.video.edit({edit="split"})
assert(#split.video == #before.video + 1)
local restored = daw.video.edit({edit="undo"})
return #restored.video
```

Run this Lua example with `./run.sh --gpui --workspace --lua показ.lua`. It selects a channel and opens the devices panel next to the video monitor. The script changes only the view.

```lua
local desk = daw.console.snapshot({})
for _, strip in ipairs(desk.strips) do
    if strip.name == "Ника" then
        daw.workspace.select({route = strip.id})
    end
end
daw.workspace.show({page = "split"})
daw.workspace.panel({panel = "devices", enabled = true})
daw.workspace.panel({panel = "video", enabled = true})
return daw.workspace.status({})
```

## Note groups

In **F8**, `workspace.status({}).piano` returns the current selection. It includes `clip`, `notes`, the step size in ticks (`step`), the zero-based page number (`page`), the lowest note (`bottom`), the copy flag (`copy`) and temporary rows (`preview`). Events in `music.snapshot` change only when you release the mouse button.

Pass `music.note_mode` the `clip`, the current `before` value from the `note_mode` field and the desired `after` value. The `sustained` mode shows note durations, while `percussive` shows attacks. The setting applies to all regions on the same MIDI track. Stop the transport and disarm recording before changing it. You can audition keys in the local F8 window.

Stop the transport and disarm recording. A `music.source` request with the `clip` field reads the full model, including material beyond the region edges, in ticks from the start of the source. The `start` field gives the region's position in the session. `bounds` holds both boundaries in the source, and `allowed` gives the permitted range. The final tick is excluded. Each entry in `notes` retains all six note fields. Each row in `events` contains the tick, type, number, value and channel. For `program`, the number and value are the bank and program numbers. For `sysex`, the value field contains only the packet length. The limit is 49,999 events including notes.

```lua
local r = daw.music.source({clip="820"})
daw.music.crop({clip=r.clip, source=r.source, start=r.start,
                before=r.bounds, after={1920,5760}})
return daw.music.source({clip=r.clip}).bounds
```

`music.crop` applies both boundaries to a single region and preserves all other linked repetitions. The `source`, `start` and `before` fields must match their current values. If the description is stale, read `music.source` again.

`music.notes` takes a string `clip`, a `mode` of `change`, `copy`, `remove`, `insert` or `voicing`, and two arrays, `before` and `after`. Each row has the form `[тик, высота, длина, атака, канал, отпускание]` (tick, pitch, duration, attack velocity, channel, release velocity). Ticks are relative to the region start, with 1920 ticks per quarter note. Channels range from 0 to 15. Take the complete original rows from the snapshot. Each note has a corresponding result at the same array index with the same release velocity. To delete notes, pass an empty `after`. The limits are 1024 notes and 64 KiB for the entire message to the engine. Stop recording and the transport first. Each command creates one history entry.

This Lua example raises the notes selected in F8 by one semitone. In a startup script, you can use `daw.music.snapshot({}).clips[1]` in place of the selection and explicitly choose the rows you need.

```lua
local p = daw.workspace.status({}).piano
assert(p and #p.notes > 0)
local changes = {}
for i, n in ipairs(p.notes) do
    assert(n[2] < 127)
    changes[i] = {n[1], n[2]+1, n[3], n[4], n[5], n[6]}
end
return daw.music.notes({clip=p.clip, mode="change", before=p.notes, after=changes})
```

The command rejects the entire batch if a note is stale, falls outside the boundaries or overlaps an event of the same pitch on the same channel, even beyond a trimmed edge. Linked regions share a source.

### Quantization and chords

For each clip in `music.snapshot`, `cc` contains `[tick,controller,value,channel]` rows, `expression` contains `[tick,kind,value,channel,key]` rows and `programs` contains `[tick,bank_msb,bank_lsb,program,channel]` rows. The last two arrays may be omitted when empty. Times are relative to the clip, in ticks at 1920 per quarter note. The API numbers channels from 0 to 15. The selected lanes appear in `workspace.status().piano.lanes` and the current channel in `piano.channel`.

`music.expression` accepts `clip`, `tick`, `channel`, `kind`, `key` and `value`. For `pitch`, use `key=-1` and a value of 0–16383, centered on 8192. For `pressure`, set `key=-1` and use a value of 0–127. For `poly`, specify a key and a value, both in the range 0–127. To delete an event, use `value=-1`.

`music.midnam` reads installed definitions while the transport is stopped. Pass empty strings for `model` and `mode`, a `channel` from 0 to 15 and −1 for both `bank` and `program` to get a `models` list of [manufacturer, model] pairs. Supply the exact model name, a mode (empty for the first), a bank from 0 to 16383 and a program from 0 to 127, or −1 for the first available value. The `banks`, `programs`, `controls` and `notes` lists contain [number, name] pairs for the selected channel. The bank number is 128×MSB+LSB. To search all banks, use `patches` with [bank, program number, name, group] rows.

Rows in `music.snapshot().tuning.keys` run from MIDI 0 to 127. Each contains `[метка, ступень, микрогерцы]` (flag, scale degree, microhertz). Flag 2 marks the tonic, 1 a mapped key, 0 a key outside the scale and −1 a skipped key. For a standard scale, the second field gives the offset in semitones from the tonic in the fourth octave. For Scala, it gives the degree relative to the start of the scale. SCL and KBM files in the project's `Import` directory can be up to 16 KiB each, with up to 128 degrees and 128 mappings. The list holds up to 128 names. The reference key must be mapped. Keys outside the KBM range get flag −1. `tuning=null` means the engine or table format is unsupported.

```lua
local t = daw.music.snapshot({}).tuning
daw.music.tuning({before=t.id, scl="Five.scl", kbm="Keys.KBM"})
return daw.music.snapshot({}).tuning.keys[65][3] / 1000000
```

For `music.interpolation`, take a `[kind,number,channel,style]` row from `music.snapshot.clips[].interpolation`. Pass `clip`, `kind`, `number`, `channel`, the current mode in `before` and the desired mode in `after`. The `linear` and `discrete` modes apply to the shared MIDI source. For `cc`, the number is the controller number. For `poly`, it is the note pitch. For `pressure` and `pitch`, pass −1. Stop the transport first. The original points stay unchanged.

`music.program` accepts `clip`, `tick`, `channel`, `bank_msb`, `bank_lsb` and `program`. The bank bytes and program number range from 0 to 127. Use `program=-1` to delete all three together. You cannot write CC0 and CC32 separately through `music.cc` because Ardour combines them with the program when reading MIDI. For other controllers in the range 1–119, use `music.cc`.

Both new operations require the corresponding capability in `hello.ops`. Stop the transport and disarm recording. Changes affect the shared source of linked clips. This Lua example uses the second channel.

```lua
daw.music.expression({clip="820", tick=960, channel=1, kind="pitch", key=-1, value=10001})
return daw.music.program({clip="820", tick=720, channel=1, bank_msb=5, bank_lsb=6, program=7})
```

### Session patterns

`music.snapshot({}).patterns` contains eight banks. The protocol numbers them 0–7, while Lua array indices start at 1. An empty array indicates a free bank. A host using a different format version preserves an unrecognized bank and returns `null` for it.

`music.pattern_store` checks for an exact match with `before` and saves `after`. Each bank holds up to eight rows of exactly 52 numbers each. The first four are the note (0–127), channel (0–15), cycle length (1–16) and step size (120, 240, 480, 960 or 1920 ticks). The remaining 16 triples give velocity (0–127), length (1–100 percent) and accent boost (0–127). Zero velocity indicates a rest. Cells beyond the end of the cycle are preserved.

`music.sequence` inserts up to 32 sections of the form `[банк, длина в тиках, повторы]` (bank, length in ticks, repetitions) into a region in one undoable operation. Repetitions range from 1 to 256. The `tick` position is relative to the start of the target clip. Each row restarts its cycle at the beginning of each repetition. Note lengths round to the nearest tick. The part stores the resulting notes, so later edits to the bank leave them unchanged. An overlap with an existing note, a truncated note or exceeding the 1024-note limit causes the entire operation to fail.

This example requires a free bank A and an empty current clip at least 30,720 ticks long in F8.

```lua
local clip = daw.workspace.status({}).piano.clip
local function row(key, channel, cycle)
    local r = {key, channel, cycle, 120}
    for i = 1,16 do
        table.insert(r, i == 1 and 90 or 0)
        table.insert(r, 75)
        table.insert(r, 0)
    end
    return r
end
daw.music.pattern_store({bank=0, before={}, after={row(36,9,16), row(24,0,15)}})
return daw.music.sequence({clip=clip, tick=0, sections={{0,30720,1}}})
```

### Groups and step entry

To insert a group of notes, call `music.notes` with `mode="insert"`, an empty `before` and 1 to 1024 rows in `after`. Each row specifies the tick, pitch, duration, attack velocity, channel (0–15) and release velocity. This mode requires the host's `music.note_insert` capability. An overlap between notes of the same pitch on the same channel, including notes hidden by trimming, or a note extending beyond the clip cancels the entire insertion.

In **F8**, with the transport stopped, `workspace.step_entry` controls step entry. Pass `clip`, `action="configure"`, a `tick` relative to the start of the current region, a `denominator` of 1, 2, 4, 8, 16, 32 or 64, a `shape` of `straight`, `dotted` or `triplet`, and a Boolean `chord`. Wait for `workspace.status({}).piano.step_entry.ready`. Events come from the MIDI track input, including a connected on-screen keyboard. The input filter applies. For chords, releasing the last key completes the step.

For `rest`, `tie`, `bar` and `stop`, pass the same five fields from the current step state with the new `action`. If `pending > 0`, wait for the host to confirm. If `held > 0`, release the keys. Both `length` and `tick` are in ticks at 1920 PPQN. The `bar` action requires a constant time signature and tempo. Cursor state is local. Note edits use the same `music.notes` operation and its history.

`workspace.piano_selection` takes `clip`, an array of exact `notes` rows and a `tools` flag for the F8 inspector. An empty array clears the selection. If the active region or note data do not match, the current selection stays intact. The `workspace.status({}).piano.tools` field reports the state of the panel, grids, threshold, strength and swing.

For MPE voices, use `music.mpe` with `clip`, `before`, `after`, `mode` and `zone`. The row format matches `music.notes`. The `lower` zone allows protocol channels 1–15 and `upper` allows 0–14. The `change`, `copy` and `remove` modes move, copy or delete pitch bend, channel pressure, CC74 and polyphonic pressure for the matching key within the note's half-open interval. In `insert` mode, pass an empty `before`. For `remove`, leave `after` empty. To quantize, use `music.mpe_quantize` with the same fields as `music.quantize` plus `zone`.

This example moves a note to another channel and doubles its length. The pressure point on key 60 at tick 1320 moves to key 62 at tick 2640.

```lua
return daw.music.mpe({clip="820",zone="lower",mode="change",
    before={{960,60,720,92,1,55}},after={{1920,62,1440,92,2,55}}})
```

Changes affect all linked repetitions. The command leaves the device unchanged and sends no RPN messages. The entire edit is rejected if voices overlap on one channel, the destination is occupied or the edit cannot preserve interpolation or point resolution. New pitch bend, pressure and CC74 lanes use discrete interpolation, as in MIDI recording. Existing curves keep their mode. Read the editor state in `workspace.status().piano` through `mpe`, `solo_channel` and `channel_colors`.

`music.quantize` requires exact rows in `before`. Enable at least one of `start` and `end`. Set both grid steps, `start_grid` and `end_grid`, to 1–1920 ticks, `strength` to 0–100, `threshold` to a value between −1920 and 1920 ticks, and `swing` to a value between −250 and 250. The algorithm and source position come from libardour. Set the threshold and swing to 0 to disable them. This example quantizes one note in the first region in the live window, even when F8 is closed.

```lua
local clip = daw.music.snapshot({}).clips[1]
local note = assert(clip.notes[1])
return daw.music.quantize({
    clip=clip.id, before={note}, start=true, ["end"]=false,
    start_grid=480, end_grid=480, threshold=20, strength=50, swing=0
})
```

`music.notes` also provides a `voicing` mode for changing the number of voices. It accepts 1 to 16 original rows and 1 to 16 new rows. Pitches must be unique within each set. All new notes start together. All notes share one channel. The original voices must start within 15 ticks of the new chord's start. Pitches shared by both sets keep their release velocity. To keep an original note, include it in `after`. For an inversion with the same number of voices, use `change`.

## Regions and automation in the live window

In a `--live` working copy, `session.regions` returns string IDs for the region (`id`) and track (`track`). With the transport stopped, GPUI, Lua and MCP share one history. The `edit.undo` and `edit.redo` commands move through it. Use `session.save` to save. See the [guide](../../doc/lab/lanes/gpui-workspaces.md#регионы-и-автоматизация) for scope and limitations. The `edit` field in `workspace.status` shows the region or automation track, mode, range, selected shape for the next fade and transition duration.

The `clip.*` commands require `region` except for `clip.time`, `clip.ripple_paste`, `clip.interval`, `clip.collect`, `clip.paste`, `clip.selection`, `clip.paste_group` and the group operations `clip.objects`, `clip.relocate`, `clip.level` and `clip.normalize`. All `automation.*` commands require `track`. All positions are in session samples except for local region envelope points. Range end positions are exclusive.

| Operation | Other arguments and result |
|---|---|
| `clip.sources` | Read-only. `first` is zero-based. The response includes `total` and up to 256 entries in `rows`. The whole region's `id` differs from the channel IDs in `sources`. `channels=0` indicates MIDI |
| `clip.bounce` | `tracks` specifies 1 to 32 audio tracks, `start` and `end` are in samples, and `name` can be up to 128 bytes. `processed` includes the processing chain up to the main output. `replace` replaces the audio within the boundaries with one new region per track. When false, the command only creates whole regions in the source list |
| `clip.place` | `region` from `clip.sources` (audio or MIDI) or the active audio playlist, `track` and `at` in samples. Creates one new placement without changing the clipboard or moving adjacent regions. The region must fit within the session |
| `clip.tags` | `region` and `tags`, up to 256 UTF-8 bytes. An empty string clears the active audio region's tags |
| `clip.snapshot` | `xrun_frames` lists XRUN warning positions from saved sources in project samples within the current region boundaries. Duplicates across channels are merged. The snapshot includes `tags`, the region effect count (`effects`), source IDs, layer, start, length, offset, level, mute and lock states, and whether fades and the envelope are active. The `fade_in`, `fade_out` and `env` curves have `mode`, `upper` and `points`, with each point pairing a local sample position and a gain factor. For splines, `knots` also stores fractional positions. The top opaque region may have `inverse_in` and `inverse_out` |
| `clip.stash` | `region`, `cut`. Copies an entire audio region, including its envelope and fades, to the internal clipboard of the open session copy. With `cut=true`, removes the region from the track |
| `clip.collect` | `track`, `start`, `end`, `cut`. Collects the parts of all layers within the interval, including gaps. With `cut=true`, cuts them in one step without moving adjacent regions. An error leaves the previous clipboard contents intact |
| `clip.paste` | `track` and `at`. Pastes from the clipboard onto the selected audio track, preserving offsets from the left edge. Each paste creates new IDs and independent curves. The length and layer limits match those of `clip.interval` |
| `clip.objects` | `regions` and `tracks` contain the unique IDs of the selected regions and exactly the audio tracks they occupy, in clipboard order. Set `mode` to `mute`, `unmute`, `copy`, `cut`, `delete`, `invert` (polarity) or `toggle_opaque` (toggle each take's opacity). Adjacent and underlying takes are preserved |
| `clip.relocate` | `regions` and `tracks` as in `clip.objects`. `targets` lists the same number of destination tracks in matching order. `at` sets the new start of the earliest region in samples. `copy` creates copies. Moving regions preserves their IDs |
| `clip.normalize` | `regions` and `tracks` as in `clip.objects`. `each` selects individual or shared gain. `peak` ranges from −112 to 0. `true_peak` uses dBTP instead of dBFS. Set `use_rms`, `rms` from −112 to 0, `use_lufs` and `lufs` from −48 to 0. All fields are required. The command compares limits against the source audio as Ardour does. Read `gain` in `clip.snapshot` afterward. The analysis timeout takes effect at a block boundary after 270 seconds. The engine client timeout for `clip.normalize` is 300 seconds. |
| `clip.level` | `regions` and `tracks` as in `clip.objects`. `db` ranges from −60 to +24. If any region would exceed the linear gain limit of 16, the entire edit is rejected |
| `clip.time` | `tracks` specifies an explicit set of audio tracks and `ranges` lists half-open intervals in samples. `mode=delete` closes up the intervals, including silence. `cut` also copies the audio with its gaps. `insert` inserts the duration of a single range at its start. The command checks positions, locks and the session boundary before editing. |
| `clip.ripple_paste` | `tracks` lists the destination tracks in order, `at` sets the position and `all_audio` controls whether other audio tracks shift. The paste uses the full span of the copied time. |
| `clip.selection` | `tracks` and `ranges` as in `workspace.select_ranges`. Set `mode` to `split`, `mute`, `unmute`, `delete`, `copy` or `cut`. Requires audio tracks. Adjacent and overlapping intervals merge before the edit |
| `clip.paste_group` | `tracks` in destination order and `at` in samples. Each clipboard lane requires a separate audio track. The command uses the first N destinations |
| `clip.interval` | `track`, `start`, `end`, `mode`. Split at the boundaries (`split`), mute (`mute`), restore sound (`unmute`) or clear (`delete`) all layers of one track within the interval without shifting time. Creates one history entry |
| `clip.layer` | `direction` can be `top`, `up`, `down` or `bottom`. Undo restores the original order of the entire stack |
| `clip.opaque` | `enabled` controls whether the region covers the material underneath. When `false`, the lower material mixes with the upper region |
| `clip.position_lock` | `enabled` sets the region's native position lock, reported in `clip.snapshot.position_locked`. Other protections remain in place |
| `clip.sync` / `clip.clear_sync` | For the first command, `at` is a position inside the region on the session timeline. `clip.snapshot.sync` returns an absolute sample position or `null`. The marker moves with the audio |
| `clip.slip` | `offset` in source samples. Preserves the region boundaries on the session timeline and checks the length of each channel |
| `clip.rename` | `name`, up to 256 UTF-8 bytes. Changes the region name and preserves the source path |
| `clip.transfer` | `region`, `track` identifying another audio track, `at` and `copy`. A false value moves the region with its original ID. A true value creates a copy |
| `clip.move` / `clip.copy` / `clip.split` | `at` sets the new start, the start of the copy or the split point, respectively |
| `clip.reverse` | `tracks` and `regions` specify an explicit set. Creates a new file for each output channel and keeps the original on disk |
| `clip.timefx` | `tracks` and `regions`, with `length` specifying the first region's length in samples. Use 0 to keep the duration. The shared ratio ranges from 0.25 to 4, `cents` is limited to ±2400, `formants` preserves formants and `fixed_end` anchors each region's right edge. All fields are required. The default engine for time stretching is StaffPad. Pitch shifting or formant preservation uses Rubber Band R3 |
| `clip.trim_fade` | `region`, `start` and `end` specify an absolute half-open interval in samples. Exactly one boundary moves. The inner end of the fade stays in place, preserving the shape and paired curve. One undo step |
| `clip.trim` / `clip.delete` | Trimming requires `start` and `end`. Deleting requires only the ID |
| `clip.gain` / `clip.mute` | `gain` ranges from −16 to 16 on a linear scale. Negative values invert polarity. Pass `enabled` to control muting |
| `clip.find_silence` | Preview only. `tracks` and `regions` specify an explicit set of regions. `threshold` ranges from −120 to 0 dBFS. In samples, `minimum` must be at least 1 and `fade` at least 0. `regions[].gaps` lists half-open intervals relative to each region's start. `gaps` counts silent intervals, `changed` counts affected regions and `pieces` counts fragments after replacement. |
| `clip.strip_silence` | Same fields. Recalculates silent intervals and runs Ardour's built-in `StripSilence` with the transport stopped. Regions without gaps stay intact. Entirely silent regions are removed from the playlist. One `edit.undo` reverses the whole operation. |
| `clip.repeat`, `clip.repeat_ranges` | `tracks` and either `regions` or `ranges`, respectively. Set `times` to at least 1 and `ripple` to `off`, `selected` or `all_audio`. The step spans the entire group, including gaps. A fractional count truncates the final repetition at the corresponding fraction of the full step, rounded to the nearest sample. Each new fragment must be at least 64 samples long. Limits are 4096 new regions and 16384 regions per session. The clipboard stays unchanged. Lua uses brackets in `daw.clip["repeat"]({...})` because repeat is a reserved word. |
| `clip.fade_range` | `tracks` and `ranges` for one or more disjoint ranges in samples. Extends the affected edges to the selection boundaries and creates equal-power crossfades with the native `Playlist::fade_range`. Requires sufficient source material beyond the edges and at least one edge within the selection. |
| `clip.fades` | `tracks`, `regions`, `edge` (`in` or `out`) and `length` of at least 64 samples. Enables each fade and preserves its shape. All selected regions must be long enough. One undo step covers the whole set. |
| `clip.fade` | `edge` accepts `in` or `out`. Set `length` to at least 64 samples or zero to disable the fade. `shape` accepts `keep`, `linear`, `power`, `fast`, `slow` or `symmetric` |
| `console.curve_splice` / `clip.splice` / `automation.splice` | Lane (`route`, `slot`, `index`), region (`region`) or fader (`track`). `mode` accepts `copy`, `cut`, `delete`, `paste` or `offset`. For paste, use `end=start`. Otherwise, use `start<end`. Times are in samples, relative to the start for a region. For `offset`, specify `delta` as a fraction of control travel from −1 to 1 or a region or fader level change from −60 to +24 dB. For all other modes, set `delta=0`. Copying leaves the revision unchanged. This clipboard is separate from the audio clipboard and lasts only for the lifetime of the current window's process |
| `clip.draw` / `automation.draw` | `region` or `track`. One stroke, one undo step. Supply strictly increasing sample positions in `times` and the same number of linear gain values in `values`. Region times are relative to the region start. Track times are relative to session zero. Accepts 2 to 1024 points |
| `console.curve_draw` | `route`, `slot`, `index`, `times` in absolute samples and `values` from 0 to 1. Discrete values are rounded. When points fall on the same musical tick, the last value replaces the previous one. Requires at least two distinct ticks |
| `clip.points` / `automation.points` | `region` or `track`. The parameters `first`, `last`, `from`, `at`, `write` and `value` work as in `console.curve_values`. Here `value` is linear gain. Times are relative to the region for `clip.points` and absolute for `automation.points`. Region endpoints are fixed in time. |
| `clip.point` / `automation.point` | `from` and `at` set the old and new positions. Equal values add or replace a point. `gain` sets the linear gain factor. Only `clip.point` uses local time |
| `clip.remove_point` / `automation.remove_point` | `from` identifies a point in the same time coordinates |
| `clip.range` / `automation.range` | `start`, `end`, `db` from −60 to +24 and `ramp_ms` from 0 to 5000. The boundaries of **both** ranges are absolute. For a region, they must fall within that region |
| `clip.envelope` / `automation.enable` | `enabled` activates or bypasses the curve while preserving its points |
| `clip.reset` / `automation.reset` | Clears the selected curve. The operation can be undone |
| `automation.follow` | `enabled` changes `session.status.follow_regions` with the transport stopped. Enabled by default. On the same track, `clip.move` and `clip.relocate` without copying move track automation points within the region, including both edges. Existing destination points are replaced. One undo restores the region and both parts of the curve. The switch itself leaves the project and history unchanged |
| `automation.prepare` | `track, mode` with mode set to touch, latch, write or none. Prepare for one explicit `transport.play` command or cancel preparation without changing the project. Read the state in `session.status.pending_fader` |
| `automation.pass_start` | `track, mode` with mode set to touch, latch or write. Starts a pass immediately. If the original curve has points, enable reading it first. During the pass, `analysis.fader_pass` contains track, mode, start, held, writing and value. `analysis.moving_faders` reports current track gain factors |
| `automation.touch` | `track, value, held` for the same fader. The value is a linear gain factor, where 1 equals 0 dB. Send false for held in the final message. In latch mode, writing continues until the transport stops |
| `automation.plugin_prepare` | `track, slot, index, mode`. Select one parameter of an enabled insert from `console.snapshot`. The touch, latch and write modes wait for the next explicit Play command. Set mode to none to cancel preparation for that parameter only. |
| `automation.plugin_pass` | `track, slot, index, mode` with mode set to touch, latch or write. Starts a linear pass immediately. If the curve has points, enable reading it first. The `analysis.fader_pass` response also includes slot, index, unit (knob position), display and value (plugin value). |
| `automation.plugin_touch` | `track, slot, index, value, held`. Pass a position from 0 to 1. On release, send the last value and held=false. Applies only to the selected port. |
| `automation.insert_prepare` / `automation.insert_pass` | `track, slot, mode`. Prepare the whole insert for one explicit Play command or start immediately. Modes match those for a single control. In `analysis.fader_pass`, indices lists the available ports, ports contains data for the affected controls, and held and writing indicate whether at least one control is in the corresponding state. Write mode records all available parameters. |
| `automation.insert_touch` | `track, slot, indices, values, held`. Supply 1 to 512 unique port numbers and the same number of values on the 0–1 UI scale. On release, send held=false and the last value of each axis being released. The entire batch is checked before application. Stepped values round to the nearest valid position. |
| `console.insert_mode` | `route, slot, mode`. Enable reading (play) or disable it (manual) for all editable, nonempty curves on the insert. Requires a stopped transport. One undo step. |
| `automation.strip_prepare` / `automation.strip_pass` | `track, slot, index, mode`. Prepare or start recording one mixer parameter. In the fader slot, indices 1, 2, 3 and 4 correspond to Trim, Mute, pan position and width. For a send, use its own send slot and index 0. Use automation.prepare for the main fader. Modes are touch, latch and write. Use none to cancel preparation. |
| `automation.strip_touch` | `track, slot, index, value, held`. Send the slider position on the 0–1 UI scale. For pan position, 1 means hard left. For width, 0.5 means mono. On release, send the last value and held=false. Finish with automation.pass_end. |
| `automation.pass_end` | `cancel` restores the previous state when true. When false or on a normal stop, the entire pass is saved as one history entry. Applies to one audio track fader, one parameter or a group of parameters on a single insert, without microphone recording |
| `automation.snapshot` | Absolute fader points in `curve`, the `enabled` state and whether the curve is `editable` |

In the tutorial session, this Lua example raises the middle of the first sufficiently long audio region by 2 dB and restores the previous state.

```lua
for _,r in ipairs(daw.session.regions({})) do
    if r.length > 30000 and not daw.clip.snapshot({region=r.id}).locked then
        daw.clip.range({region=r.id, start=r.start+10000, ["end"]=r.start+20000, db=2, ramp_ms=5})
        local edited = daw.clip.snapshot({region=r.id})
        daw.edit.undo({})
        return #edited.env.points
    end
end
```

## Quick Lua test

Save the following code as `pattern.lua` in UTF-8.

```lua
local before = daw.session.status()
daw.view.show {panel = "sequencer"}
daw.midi.tempo {bpm = 112}
daw.midi.toggle {step = 3, note = 60}
daw.region.select {index = 0}
daw.region.gain {delta_db = -2}
daw.fx.rename {slot = 0, label = "Баланс"}
return {before = before, after = daw.session.status(), notes = daw.midi.pattern()}
```

With Cargo on your PATH, run the following command from the source tree to test the script without connecting to an audio device.

```sh
cargo run -p daw-lab -- --backend silent --lua pattern.lua
```

The `daw.midi.toggle` command toggles a note. If the note is already present in the selected cell, the command turns it off. To call a command by name, use `daw.call("midi.tempo", {bpm = 112})`. Calling `daw.call("session.status")` is equivalent to calling `daw.session.status()`. The editor converts the first value after `return` to JSON and uses it as the script result. For Lua arrays, use consecutive keys starting at 1. Region, slot and step indices in DAW command arguments start at 0.

The editor embeds Lua 5.4 through [mlua](https://docs.rs/mlua/0.11.6/mlua/struct.Lua.html). The script runs once. An error stops the script, but earlier commands remain in effect. There is no transaction spanning multiple commands yet. Scripts that use the Ardour globals `Session`, `Editor` and `LuaSignal`, the `ardour {...}` metadata block or `factory` handlers still require manual porting.

Scripts can perform basic operations on numbers, strings, UTF-8 text and tables. Use `return` to provide the result. Scripts cannot access `os`, `io`, `require` or `debug`, load bytecode, load code dynamically or catch errors. The string functions `dump`, `gsub`, `match`, `gmatch` and `find` are disabled. Each run allows up to 256 KiB of source code, 16 MiB of Lua memory, 256 commands and roughly two million instructions, with a 10-second time check. The result is limited to 65 536 nodes, a depth of 24 and 1 MiB of text in total. Checks between instructions and commands cannot interrupt a Rust call already in progress. This restricted environment runs inside the editor process. Run only trusted scripts.

## Connecting an MCP client

In the client settings, choose the stdio transport, set the program to the absolute path of the compiled `daw-lab` executable and pass `--mcp` as an argument. You can start with read-only access. The following example for clients with an `mcpServers` section uses a placeholder path to the executable.

```json
{
  "mcpServers": {
    "daw-local": {
      "command": "/absolute/path/to/daw-lab",
      "args": ["--backend", "silent", "--mcp"],
      "env": {"DAW_MCP_READ_ONLY": "1"}
    }
  }
}
```

In this mode, only `session.status`, `session.regions` and `midi.pattern` are available. The server hides all other tools and rejects direct calls to them. Even a read-only client can see region text. To allow editing, remove `DAW_MCP_READ_ONLY` and restart the instance. Without this variable, the client can call all 16 commands, including playback. The editor does not ask for confirmation before each edit. Use the client’s permission settings to restrict access. The read-only flag applies only to MCP. It does not restrict users in the GUI.

The client needs access to a graphical session. The server opens no network port. Standard output is reserved for JSON-RPC messages, with one UTF-8 line per request. Tool names contain dots. The newer protocol uses [MCP 2026-07-28 metadata](https://modelcontextprotocol.io/specification/2026-07-28/basic) and [server/discover](https://modelcontextprotocol.io/specification/2026-07-28/server/discover). The following example shows the messages the client sends.

```jsonl
{"jsonrpc":"2.0","id":1,"method":"server/discover","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}}}}
{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}}}}
{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}},"name":"session.status","arguments":{}}}
```

For a client using the [2025-11-25 handshake](https://modelcontextprotocol.io/specification/2025-11-25/basic/lifecycle), send `initialize` first. After receiving the response, send the `notifications/initialized` notification. Subsequent calls can omit the metadata required by the newer profile. The last request below requires write access.

```jsonl
{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"local-test","version":"1"}}}
{"jsonrpc":"2.0","method":"notifications/initialized"}
{"jsonrpc":"2.0","id":2,"method":"tools/list"}
{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"view.show","arguments":{"panel":"piano"}}}
```

## Command registry

All listed fields are required. Use integers for all numeric values. The server rejects extra fields. In Lua, you can query the state without passing an empty object.

| Name | JSON arguments | Action |
|---|---|---|
| `session.status` | `{}` | Return the current session and transport state |
| `session.regions` | `{}` | List the regions in the project |
| `midi.pattern` | `{}` | Return the current MIDI pattern |
| `transport.play` | `{"playing":true}` | Start playback, or stop it if the value is false |
| `transport.seek` | `{"frame":48000}` | Seek to a nonnegative audio sample position |
| `transport.loop` | `{"enabled":true}` | Set loop mode |
| `region.select` | `{"index":0}` | Select the region at the specified index |
| `region.gain` | `{"delta_db":-2}` | Adjust the selected region’s gain by the specified number of dB, from −24 to +24 per call |
| `mixer.fader` | `{"delta_db":-3}` | Move the output fader by the specified number of dB, from −24 to +24 per call |
| `fx.bypass` | `{"enabled":true}` | Bypass the effects chain |
| `fx.rename` | `{"slot":1,"label":"Характер"}` | Rename slot 0 or 1. Use 1 to 64 characters. Blank labels and control characters are invalid |
| `edit.undo` | `{}` | Undo the last project change |
| `edit.redo` | `{}` | Redo the last undone change |
| `view.show` | `{"panel":"mixer"}` | Open editor, mixer, piano, sequencer, samples or video |
| `midi.toggle` | `{"step":3,"note":60}` | Toggle note 36…84 at step 0…15 |
| `midi.tempo` | `{"bpm":112}` | Set the pattern tempo to 40…240 BPM |

Most commands return a state snapshot. The fields `rate`, `frames` and `frame` give the sample rate, length in samples and position in samples, respectively. The `selected` field holds the region index. The fields `region_gain_db`, `fader_db`, `labels` and `bypass` describe the mixer state. The snapshot also includes `playing`, `loop`, `panel`, `bpm`, `backend`, `name` and `pending`. When `pending=true`, audio is still being recalculated. The `session.regions` command returns an array of regions with the fields `start`, `end` and `text`. The `midi.pattern` command returns an object with the fields `bpm`, `notes`, `levels` and `muted`.

Project rules apply in addition to general input validation. Selecting a region moves the playhead to its start and clears the time selection. If you have selected a range with the mouse, `region.gain` applies to that range. To process a whole region, call `region.select` first. The resulting gain is limited to −24…+12 dB and the output fader to −48…+6 dB. Changing gain turns off bypass. Enabling looping moves the playhead to the start of the selection. If a response is lost, query the state again before retrying. Calling `region.gain` twice applies the adjustment twice.

## Automated checks

```sh
cargo run -p daw-control
cargo test -p daw-control
```

The first command prints the command catalog without starting the editor, making it easy to compare schemas across versions. The unit tests call the handler with a test executor. They cover discovery, both protocol modes, read-only restrictions, input errors, Lua and termination of an infinite loop. For an end-to-end check with the editor window open, call `session.status`, `view.show` and `midi.tempo` in order, then query `midi.pattern` again and compare the result with the sequencer.

The stdio handler processes requests sequentially. The input limit is 1 MiB per message before the line delimiter. The rate limit is 60 tool calls per one-second window. Successful calls return `structuredContent` and text in `content`. Arrays and scalars are wrapped in a `value` field. An unknown tool causes a protocol error. An invalid parameter value or a failure in the executor produces `isError: true`. Notifications receive no response. Reading stops at EOF. This version does not support cancelling a command in progress, streaming subscriptions, resources, tasks, per-project authorization or HTTP access.

During local recording, `workspace.status.capture_wave` contains only the bounds of the continuous visible waveform history (`start` and `end` in samples relative to the shared file), the per-pass offset `skip` and the count of samples skipped by the display (`missed`). The counters are zero outside recording. Gaps in the preview do not indicate whether data was lost on disk. Lua and MCP can read these values. The local engine sends the samples themselves only to the GPUI window. Serialized state and Lua and MCP responses omit the samples.

### Onset detection

With the transport stopped, `clip.find_onsets` analyzes the selected audio regions. This Lua example uses IDs from the current working copy.

```lua
local function review(track, region)
    local q = {tracks={track}, regions={region}, mode="percussion",
        threshold=-35, sensitivity=40, ["function"]=3, peak=0.3,
        silence=-90, interval=4, gap=3}
    local result = daw.clip.find_onsets(q)
    return {tracks=q.tracks, regions=q.regions, times=result.times,
            preview_revision=result.revision}
end
```

The `times` array contains unique sample positions on the session timeline. The response also includes `regions` with a separate list for each region. Review the list, remove unwanted positions and call `daw.clip.split_onsets(plan)` if any positions remain. Each selected region is split at every position strictly inside its boundaries, even if the onset fell below the threshold on an adjacent microphone. The engine rejects plans based on an earlier revision. For note onset detection, use `mode="note"`. Choose function 0…7 in Ardour menu order, a peak threshold of 0…1, a silence threshold in dB and an interval and gap in milliseconds.

The `clip.next_transient` command takes `tracks`, `regions`, `frame` and a Boolean `forward`. It returns `frame` or null. An empty region array enables a search across playlists. To move the playhead, call `transport.seek` separately. The built-in transient analysis for navigation runs independently of the selected Rhythm Ferret settings.

The `workspace.nudge` command accepts a `samples` value from 0 to 4 294 967 295 and a display unit (`unit`) of timecode, samples, milliseconds, seconds or frames. Zero restores the default of five seconds at the current sample rate. For example, call `daw.workspace.nudge({samples=173,unit="samples"})`. Check the result in `workspace.status.nudge_samples`. The latency for the preset is available in samples in `session.status.analysis.output_latency`. The view history tracks saving and undoing changes to the nudge distance. Move the playhead separately with `transport.seek` and move regions with `clip.move` or `clip.relocate`.

### Audio region properties

Stop the transport and call `clip.inspect` with a `region` ID from `clip.snapshot`. The measurement reads the source material for all channels over the entire region and can take time on a long recording. The response includes `revision`, the linear `peak` before gain, source filenames without paths in `files`, insert names in `processors` and the `before_fx` flag. Check that the snapshot refers to the same revision.

A single `clip.properties` command sets all the fields. Pass the `region` ID, the `preview_revision` number from inspect, `name`, the absolute session position `start`, the offset from the start of the file `offset`, the region length `length`, `marked` and the relative sync point position `sync_offset` (0 when the marker is off). All times are in samples. The `gain` factor is a signed linear value with a maximum magnitude of 16. The fields `muted`, `opaque` and `before_fx` are Boolean. The engine rejects edits outside the source or session bounds, revision mismatches and edits to locked regions. Moves respect `automation.follow`. One undo reverses the entire edit. The `workspace.status.properties` object shows the panel state, including the input field, peak and whether editing is allowed.

### Effects on a single audio region

With the transport stopped, call `clip.fx_list` with `region` to get `chain`, `revision` and `before_fx` without measuring the peak. The same chain is available in `clip.inspect`. Each entry includes a stable `id`, the `uri`, a name, the region’s channel count and the control ports in `controls`. Values use the plug-in’s native units. The `unit` field gives the control position in the interface. Changes affect only the instance in this region. Use `edit.undo` and `edit.redo` to undo and redo changes in the session history.

| Command | Arguments in addition to `region` |
|---|---|
| `clip.fx_insert` | A `uri` from `console.snapshot.effects`. Appends the insert if the channels are compatible. Up to 16 inserts are allowed. LSP plug-ins with external sidechains are excluded. |
| `clip.fx_move` | Pass `slot` and the zero-based destination index `target`. |
| `clip.fx_remove` | Pass `slot`. Undo restores the state, order and ID. |
| `clip.fx_parameter` | Pass `slot`, `index` and a `value` from 0 to 1. The engine applies the port’s scale. |
| `clip.fx_values` | Pass `slot` and equal-length arrays of `indices` and `values`. Use plug-in units for the values. All ports are validated before any values are written. |
| `clip.fx_fade` | Set `before=true` to apply fades before processing. Pass false to apply them afterward. |

The `clip.split`, `clip.copy` and `clip.transfer` commands, clipboard pastes, repeats and edits to partial ranges preserve the chain on each new region. Query `clip.fx_list` again for each copy. Each copy has distinct insert IDs. Moving without copying and redoing an undone action preserve IDs. When you copy part of a region, point times are relative to the new region’s start. Copies include the plug-in state Ardour saves in the project. They exclude running filter state and data retained from previous processing blocks.

For each available control, `automation` contains the `play`, `step` and `beats` flags and an array of points in the form `[отсчёт, значение от 0 до 1, значение плагина]` (sample position, normalized value, plug-in value). Editing requires a stopped transport and a region timebase in samples. Pass `region`, `slot` and `index` to all commands below. Time zero is the start of the region. The endpoints of the curve have fixed positions, but you can change their values. The first edit automatically enables Play.

| Command | Additional fields |
|---|---|
| `workspace.region_line` | The selected curve appears in `workspace.status.region_line`. To return to gain, pass an empty `slot` and `index=0`. |
| `clip.fx_curve_point` | Pass `from`, `at` and a normalized `value`. Use identical times to add a point. |
| `clip.fx_curve_remove` | Specify `from` for an interior point. |
| `clip.fx_curve_draw` | Pass 2 to 1024 strictly increasing `times` and the same number of normalized `values`. This is a single edit. |
| `clip.fx_curve_range` | Pass `start`, `end`, `value` and a `ramp_ms` value from 0 to 5000. Points outside the range remain unchanged. |
| `clip.fx_curve_mode` | The `mode` field accepts `manual`, `play` or `clear`. The first preserves the points and the last replaces them with a flat line. |

The `uri` identifier in `console.snapshot.effects` uses the format specified by `format`. For LV2 it is a URI. For an indexed VST3 plug-in it is the class UID (`ABCDEF019182FAEB5765726D526E6E31` for RNNoise). The same value is accepted by `console.insert`, `console.insert_chain`, `console.insert_at`, filters, favorites and editor selection. The channel strip returns `slots[].vst3` and reports `latency` in samples. A parameter change can trigger a separate latency notification without a new revision. If `entry_steps` is positive, the generic editor displays steps, while `console.value`, `console.values` and automation accept the underlying values in the range 0…1. For example, when Grace Period has `entry_steps=500`, the value `0.09` corresponds to 45 steps. For LSP VST3, check the actual `min`, `max` and `value`. For Compressor Mono (`647370206B316D202020202062677379`), set Output gain at index 6 to 1 for unity gain or about 1.995262 for +6 dB. Pass this gain to `console.value`. The `console.parameter` method takes the normalized knob position. The profile handles catalog keys 64…101 in the same way as the first 64.

When the region panel is open, `workspace.status.properties.fx` shows the search mode, selected ID, visible row, input and history. For this panel, `workspace.native_editor` takes a `route` of the form `region:801`, the `slot` ID and the `enabled` flag. Use the actual region ID. With the transport stopped, the native editor sends changes at the end of each gesture. Reopen the panel after an external edit.

### Explicit region groups and menus

The `clip.objects` command supports `group` (at least two regions) and `ungroup`. Pass the region IDs in `regions` and exactly the corresponding audio tracks in `tracks`. The command operates on the listed objects. It does not automatically expand a list of IDs supplied by a script. The `clip.snapshot.rgroup` field corresponds to Ardour’s rgroup field. A value of 0 means no group is set, 1 explicitly disables grouping and odd numbers greater than 1 identify user groups. Compare values only within a single session. Do not construct them manually. A copy gets a different ID. One undo restores all previous IDs.

The `workspace.status.menu` field gives the number of the open menu. The `menu_path` array contains the zero-based index of the selected row at each level. An empty entry denotes an open column with no row selected. To control audio, call the commands directly, regardless of menu layout.

For the «Усиление» (Gain) submenu, `clip.objects` supports `unity` (positive unity gain, including a polarity reset), `toggle_envelope` (toggle the envelope independently for each region) and `reset_envelope` (a flat envelope at unity gain, keeping its enabled state). Each mode also works on a single region. For compatibility with older scripts, `clip.reset` retains its original behavior and also disables the envelope.

### Trimming multiple audio regions

The `clip.trim_edges` command takes `tracks`, `regions`, `edge` and a position `at` in session samples. For `front` and `back`, specify the new boundary. For `previous` and `next`, you can pass 0. The engine looks up the boundaries in the corresponding playlist. If there is no adjacent region, that region stays unchanged. The engine rejects the entire edit if it would extend beyond the source, leave fewer than 64 samples, affect a locked region or use invalid IDs. Material outside the selection stays in place.

## Creating sessions and listing recent sessions

In live mode, `daw.session.create({name="Сессия 01"})` creates an empty 48 kHz project with a stereo master in a separate folder. Stop the transport first. The command returns `name`, `id` and `rate`. The current session and its history remain intact. Press **Ctrl+Shift+O** to open the new session. It is a separate document on disk, so a normal undo will not delete it. The `daw.session.recent({}).sessions` command lists up to 128 closed working copies with the ID, active snapshot name and modification time in Unix seconds. Treat names as untrusted user input.

To control a new session over stdio from the start, run `./run.sh --gpui --new "Сессия 01" --mcp`. Each window has its own process. Commands sent to a process affect only its window.

## Importing audio and MIDI into the working session

MIDI import supports SMF types 0 and 1 with a metrical timebase. The `clip.import` command accepts MIDI files in a separate batch and preserves the session tempo. Use `clip.import_midi` to choose an instrument for new tracks and decide whether to split by channel.

```lua
daw.clip.import_midi({files={"Band.mid"}, track="new", at=0, instrument="reasonable", split=true})
```

With `instrument="none"`, the command creates MIDI tracks without a synthesizer. With `split=false`, all channels in each part stay together. The `track="sources"` option adds material to the source list. Supply an existing MIDI track ID to insert the parts in sequence in a free section of the track. You can pass a whole MIDI source ID and a track ID to `clip.place`. Copies share the same source. MIDI input limits are 64 MiB and 64 tracks per file, with up to 32 parts and fewer than 50 000 channel events per batch. The session editor’s limits also apply.

The `clip.inbox({})` call returns a `files` field listing audio and MIDI filenames from the `Import` folder next to the active working snapshot. Put files there in advance or select them locally with Ctrl+I. Pass `clip.import` the names from this list, a position `at` in samples and a `track`. For sequential placement, supply an audio track ID. Use `new` for parallel placement or `sources` to add files only to the source list. You can insert regular audio during playback if the processing graph is editable. Stop the transport for MIDI. Turn off recording and export during import. Each batch can contain up to 16 files totaling at most 2 GiB. One undo reverses the entire insertion.

```lua
local list = daw.clip.inbox({})
if #list.files > 0 then
    daw.clip.import({files={list.files[1]}, track="new", at=daw.session.status({}).frame})
end
```

### Sample rate conversion on PCM import

In the **Ctrl+I** dialog, press **Q** or select a mode with the mouse. The default is Ardour’s regular import. To select the algorithm explicitly via MCP or Lua, use the following dedicated command.

```lua
daw.clip.import_pcm({files={"Дубль.wav", "Зал.aiff"}, track="new", at=120000, quality="high"})
```

- `standard` is faster. `high` provides better alias rejection. Both modes use a Rust filter without normalization, resample to the session rate and preserve the channel count. The length is rounded to the nearest sample, with ties rounded up.
- The [reader](playlist-render.md) limits apply to PCM in WAV/BWF, RF64, Wave64, AIFF/AIFC and CAF. Streams at the session rate go directly to Ardour without resampling. For other rates, the importer creates a temporary Float32 WAV copy. Resampling converts a valid BWF timestamp to the session rate. Other source container fields are discarded. The «В начало сессии» (Session start) and «К головке» (Playhead) modes set placement independently of the timestamp.
- Use `clip.import` for MIDI, compressed audio and other unsupported formats. If any file fails, preparation stops before any file in the batch is inserted. The 2 GiB limit includes temporary copies. Files in `Import` remain unchanged. Dragging files in from outside the application uses regular import.
- The `workspace.status.import_dialog.quality` field accepts `native`, `standard` or `high`. For `native`, call `clip.import`. The `track` and `at` arguments and the single undo operation work the same way as for regular import.

### Placing takes by BWF timestamp

In **Ctrl+I**, select the files and choose **BWF · B** to return processed dialogue to its original positions. **BWF от точки · Shift+B** (BWF from a point) aligns the earliest timestamp with the selected point and preserves the intervals between files. Choose «С начала» (From start), «Головка» (Playhead) or «Точка» (Point). This disables absolute placement and keeps relative offsets if already enabled. You can use an existing audio track or create new tracks. Inserting on one track preserves overlaps. You can select the files in any order. In MCP, `clip.import_bwf` uses absolute timestamps.

```lua
daw.clip.import_bwf({files={"line.wav", "reply.wav"}, track="new", quality="high"})
```

The command accepts `native`, `standard` and `high`. It takes no `at` argument. Each WAV or RF64 file supplies its own BWF `TimeReference`. For a file at 44.1 kHz with timestamp 110250, the corresponding position in a 48 kHz session is 120000. Zero is a valid timestamp. If any file lacks a valid, unambiguous timestamp, the entire batch is rejected. Each region must start no earlier than the session start and no later than 24 hours after the session end. A locked boundary will not extend. Positions are measured from zero on the timeline. For external recordings with a time-of-day clock, check that the session and the recordings share the same time origin.

In this mode, `workspace.status.import_dialog` reports `bwf=true` and `at=null`. Adding files to the source list does not place them on the timeline. Use [`--render-playlist --bwf`](playlist-render.md) to export a marked range.
