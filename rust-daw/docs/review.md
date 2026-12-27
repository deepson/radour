# Reviewing a cut in Radour

**English** · [Русский](review.ru.md) <!-- languages -->

V2 design brief. The author pauses playback, marks a cue, a section of audio or a detail in the frame, and leaves a note. When a film has several cuts, the author needs to be able to describe a shared change once and accept it in just one cut. A single author working with a local assistant needs no collaboration server.

## Scope of the current release

- [Local control](control.md) already supports `session.status`, `workspace.status`, `cue.list`, `cue.segment`, `video.snapshot`, `video.step` and `video.edit`. For context around a cue, use `cue.segment` with the `context` action. The `punch` action sets the boundaries. The author still controls the microphone. `cue.import` replaces the entire list.
- [V1 editing](../../doc/lab/lanes/gpui-video.md) is limited to one sequential video track and 32 sources at creation time. Embedded audio and cues follow the picture. Other voices, MIDI, background audio, markers and automation may stay at their original times. Reordering currently requires a copy with all elements in sync.
- `video.snapshot` does not capture screen pixels. Getting the exact frame from the media stream requires a separate step, including its presentation timestamp (PTS), cropping information and a check that the decoder returned the requested position. Send an image only when the author explicitly asks. Routine status polls must exclude the frame, the home directory path and the contents of all tracks.
- Version 0.3 supports text notes, notes on audio and on areas of a sequence frame, status changes, edit history, a single subtitle line and the current editor context. You can explicitly [transfer an open frame note to another cut](#one-note-in-two-cuts) with the same ID. The note list contains no images, chat history or file paths.

## Context of the open editor

In the open GPUI editor, call `workspace.review` through local MCP with an empty object. In Lua, call `local r = daw.workspace.review({})`. The command takes a single snapshot of the interface state. It does not read media files, modify the session, move the cursor or start recording.

| Field | Meaning |
|---|---|
| `project`, `instance`, `revision`, `snapshot` | Project ID, active instance of the working copy, its revision and the active snapshot name. Reopening the copy changes the instance. |
| `frame`, `cursor`, `rate` | Last confirmed transport position in samples, visible cursor position and audio sample rate in Hz. The positions can differ during a drag. |
| `rolling`, `stopped`, `busy` | Before adding a note to an exact frame, stop the transport and wait for `stopped=true`, `busy=false` and `frame=cursor`. |
| `selected`, `selection` | Current strip and explicit selections of objects, tracks, time ranges and ruler ranges. The response includes up to 256 items of each kind. If `truncated=true`, narrow the selection. A ruler selection does not imply a track. |
| `cue_version`, `cues` | Subtitle revision and the current filtered set. `selected` identifies the selected cue. `active` lists up to 32 cues at the cursor. `more` indicates whether there are others. Each entry gives the index within the set, plus `start`, `end` and `locate` (including the lead-in), all times in samples. During the lead-in, the selected line may not yet be audible. For the text and speaker, call `cue.list` with the index in the same set. |
| `picture` | For a linked cut, the zero-based output frame, `frame_ticks`, `ticks_per_second`, `insert`, `source` and the start of the corresponding source interval in `source_ticks`. Without a link, this is `null`. This position is on the sequence grid. For variable frame rate (VFR) media, you still need to look up the source PTS. |

Request fresh context whenever the instance, revision, selection, speaker filter or cursor changes. Neither the cue number within a filter nor the insert ID in the current working copy is a lasting reference to the source on its own. The command returns neither note content nor frame pixels.

## Mark an area of a frame

You need a linked V1 cut and access to the original media. Stop the transport and choose **Alt+J → Кадр…** (Frame…) or press **F** in the list. Wait for the frame to appear. Drag in any direction to outline the area. **Backspace** restores the full frame. Press **Enter**, type your note and press **Enter** again to confirm. Save the working copy. To check the detail, select the row and press **Enter**. The transport moves to the start of the frame, and the window shows the outline and original text. **Esc** returns to the list.

For automation, use `workspace.review`. Check the project and make sure the transport is stopped and no actions are pending. Pass the zero-based **sequence frame** number from `picture.frame`. The top-level `frame` field in the same response is measured in audio samples and cannot be used for this command.

```lua
local r = daw.workspace.review({})
assert(r.stopped and not r.busy and r.review_token and r.picture and r.picture.media_revision)
local note = daw.review.frame({
  token = r.review_token, frame = r.picture.frame,
  area = {250000, 200000, 750000, 700000}, text = "Сверить положение руки"
})
assert(note.items[1].available)
```

- `area` gives the left, top, right and bottom edges in millionths of the image width and height. The origin is at the top left. The coordinates exclude margins around the video. For the full image, use `[0,0,1000000,1000000]`.
- In `review.list`, `target.mark` holds the original anchor. `position` gives its location in the current cut. Within it, `insert` identifies the current insert, `frame` gives the frame number, and `start` and `end` give the sample boundaries, excluding the end. A split can create a new insert ID. The lookup uses the project item, media revision and source position in ticks. If a repeat makes the match ambiguous, the frame has been cut out or the grid is incompatible, the response contains `available=false` and `position=null`. You can still read and resolve the note.
- The window waits for the decoder to return the exact sequence tick. For VFR files, the sequence frame number may differ from the index of the decoded source frame. The command sends no pixels to the chat.
- FilmCraft identifies a media revision by file size, fingerprints of the beginning and end of the file, and modification time. Radour checks these when opening the project, recalculating the cut and adding a note. This local check cannot detect changes in the middle of a file if its size and modification time stay the same. A copy with a different timestamp may need verification again. Anchoring is disabled for proxies, generators and unavailable originals. Radour does not monitor files continuously. Reopen the project after external edits.

## One note in two cuts

1. Stop playback in the first cut. In the **Alt+J** list, select an open frame note and press **Ctrl+C** or click **Копировать** (Copy). The system clipboard receives the text and coordinates without the image or video file path. Use this only for notes you can safely put on the clipboard.
2. In the second linked cut, stop the transport, open **Alt+J** and press **Ctrl+V**. Check the note text and the frame number **in this cut**. **Esc** closes the preview without making changes. **Enter** adds the note. Save both working copies.
3. Select the row and press **Enter** to jump to the frame. The shared ID lets you match the note across the two lists. Resolving, reopening and undoing affect only the current project. Changes do not sync automatically between projects.

For example, trimming the first 54 frames of a shot moves source frame 100 to frame 46 if the insert starts at zero. Radour recalculates the position using the destination project's audio sample rate. File and insert numbers may differ between projects.

Radour checks the media revision, source position, frame grid, image dimensions, pixel aspect ratio and scaling mode. Only standard clips with default positioning and no additional effects qualify. Cropping, a different display aspect ratio, a deleted frame or multiple uses of a frame require manual review. In these cases, create a separate note in the relevant version. You cannot add the same ID twice. This operation transfers one note explicitly, without accessing the other project or syncing notes in bulk.

Lua and MCP support the same actions. The commands do not access the clipboard. The caller passes the packet containing the text between local processes.

```lua
-- In the source project, verify the ID in review.list.
local packet = daw.review.copy_frame({id = id}).packet
-- In the destination project, show the author the text and frame first.
local plan = daw.review.preview_frame({packet = packet})
-- Only after the author confirms the selected insert.
local added = daw.review.paste_frame({
    packet = packet, frame = plan.position.frame, token = plan.token
})
assert(added.items[1].id == plan.note.id)
```

## Audio and text notes

1. Stop the transport. Select one range on a track or the timeline ruler. Selecting several separate intervals does not combine them into one continuous range.
2. Open **Окна → Замечания** (Windows → Review notes) or press **Alt+J**. Press **R** to attach a note to the range. Before saving the note, check the label for the track, time and sample count. Ruler selections and selections across multiple tracks refer to the whole project. Click **Текст** (Text) or press **N** to create a note without a time position.
3. Enter up to 768 characters. **Enter** applies the note, **Shift+Enter** inserts a line break and **Esc** returns to the list. To jump to the marked position, select the row and press **Enter** or double-click it. The arrow keys move between rows. Page Up and Page Down move between pages. **Готово** (Done) resolves the note. **Вернуть в работу** (Reopen) opens it again.
4. Creating a note and changing its status are part of the session history. Close the panel, use the usual undo or redo command and save the working copy. Each snapshot keeps its own list. If you send the project to a colleague, remember that the session file contains the notes. Anyone who can read the file can read them.

Audio positions are fixed in session samples. The end is exclusive, and the start can be zero. Moving or replacing a region leaves the note in place. Changing the sample rate, deleting the linked track or shortening the session past the note boundary disables the jump. Check the content after editing. A separate link to the source and take number is still planned.

Call `workspace.review`, check the project ID, selection and revision, then pass `review_token` and explicit coordinates. `review.list` returns up to 16 entries starting at a zero-based index, their status and a fresh token. For a text note, pass `track="project"`, `start=0` and `end=0`. For an audio note, the end must be strictly greater than the start. If there is a conflict, check the context again and request the current version. The command does not start recording or change the audio.

```lua
local r = daw.workspace.review({})
assert(r.stopped and not r.busy and r.review_token and not r.selection.truncated)
assert(#r.selection.ranges == 1 and #r.selection.tracks == 1)
local span = r.selection.ranges[1]
local added = daw.review.add({
    token = r.review_token, text = "Сверить дыхание на стыке",
    track = r.selection.tracks[1], start = span[1], ["end"] = span[2]
})
local id = added.items[1].id
-- After listening and getting confirmation from the author
daw.review.resolve({id=id, token=added.token, resolved=true})
daw.session.save({})
```

Radour stores the data in `Extra/RadourReview` version 1. Each snapshot holds up to 512 entries. Each entry stores the ID, text, status, sample rate, original revision and target. The buffer between Rust and the engine carries one changed entry. The list is read from XML when opened or when notes change, outside the audio thread. An unknown version or a damaged entry blocks edits to the entire list. Back up the project before saving it again in other versions or applications.

## Attach a note to a take

Select one audio region, press **Alt+J → T** (**К дублю…**, Attach to take…), type your note and press Enter. In the note list, Enter selects that region and moves the cursor to the start of the marked section. The track must be visible. After a move or trim, Radour calculates the position from the source samples. To anchor the note to a fixed session position, select a time range and use **Alt+J → R**.

The window attaches the note to the whole region. In Lua and MCP, `review.take` accepts any nonempty section within it, down to a single sample. Pass the boundaries as absolute session sample positions. The end is exclusive.

```lua
local r = daw.workspace.review({})
assert(r.stopped and not r.busy and #r.selection.regions == 1)
local id = r.selection.regions[1]
for _, clip in ipairs(daw.session.regions()) do
    if clip.id == id then
        local added = daw.review.take({
            token = r.review_token, region = id, start = clip.start,
            ["end"] = clip.start + math.min(clip.length, r.rate),
            text = "Проверить начало этого дубля"
        })
        assert(added.items[1].position.start == clip.start)
        break
    end
end
```

The target stores the region ID, a fingerprint of the ordered source IDs and the boundaries within the source. `review.list` returns the current `position` with the fields `region`, `track`, `start` and `end`. If the sources change, the original region disappears or a trim removes any part of the marked material, the response contains `available=false` and `position=null`. A copy of the take on another track cannot take over the note. Undoing the edit restores the link. This mechanism cannot detect files replaced by another application if their source IDs stay the same.

## Attach a note to a cue

First import an ASS or SRT file into the session. Stop the transport and select a line in the cue log. Press **Alt+J → C** or click **Реплика…** (Cue…). Check the time, character and start of the text in the header. If no line is selected, exactly one cue in the current filtered set must be active at the current position. Enter the note and press Enter. Press Enter again to jump to the cue with the current lead-in and auto-play settings.

```lua
local sheet = daw.cue.list({first=0})
local line = assert(sheet.items[1])
local notes = daw.review.list({first=0})
local added = daw.review.cue({
    index=line.index, cue_token=assert(line.token), token=notes.token,
    text="Уточнить ударение в названии станции"
})
local position = assert(added.items[1].position)
assert(position.index == line.index and not position.text_changed)
daw.session.save({})
```

Changing the speaker filter changes the index within the set. The note stores the cue number in the full document, a fingerprint of the original bytes including the timing and character, and a separate fingerprint of the text. From the first text edit onward, the `radour-origin` attribute preserves the original document fingerprint. After `cue.replace_text`, the edited line shows **Текст изменён** (Text changed). Restoring the original wording clears this label. The `position` field contains the current `index` and `scope`, the `start`, `end` and `locate` positions in samples with the offset applied, and `text_changed`.

If a speaker filter hides the line or the imported bytes differ, the response contains `available=false` and `position=null`. Clear the filter or undo the import. Radour does not match similar text. Reimporting an exact copy of the original file restores the link. External subtitles supplied at launch and cues from a linked video cut do not yet support this type of anchor.

## Edit a cue in the working session

With the transport stopped, open the context menu for a line in the cue log or on the ruler and choose **Изменить текст реплики…** (Edit cue text…). The text starts out selected. Shift+Enter inserts a line break. Ctrl+Z and Ctrl+Shift+Z move through the local edit history. Enter applies the edit and Esc discards the draft. After that, use the session's undo command. Save the session to take your changes to another computer.

Import external subtitles first. Subtitles linked from a cut are still read-only. Edits preserve timecodes, speaker, styles, cue order, original document encoding and track rules. The source file on disk stays unchanged. To change text on both sides of a formatting change, make two edits. Radour rejects ambiguous replacements. If the revision or filter changes, copy your draft and check the cue again.

In Lua and MCP, take the index and token from the same page of the active set. Before writing, check that the text, speaker and timing match the cue you intend to change. For brevity, this example checks only the text.

```lua
local row = daw.cue.list({first=0}).items[1]
assert(row and row.token and row.text == "Старая строка")
daw.cue.replace_text({index=row.index, token=row.token, lines={"Новый текст", "Ещё одна строка"}})
```

## Check an anchor locally

The [Rust core](../crates/core/src/review.rs) can find every use of a single source frame. To check the [sample input](../crates/core/examples/review.json), run these commands from the repository root.

```sh
rust-daw/dev.sh run --locked -p daw-lab-core --example review < rust-daw/crates/core/examples/review.json
rust-daw/dev.sh test --locked -p daw-lab-core --test review
```

The command reads up to 8 MiB of JSON from stdin and writes JSON without changing files or accessing the engine or network. Each cut has its own output frame rate expressed as a fraction. Audio boundaries use absolute output frame times rounded to the nearest sample. The `map.table` array gives the source frame number for each output frame, including repeats and reverse playback. For a direct mapping that advances one frame at a time, use `map.one_to_one.first`. If no mapping is available, use `"map": "unknown"`. For VFR, first obtain a reliable mapping from the PTS values. The example does not decode video.

Without `anchor.only`, the command checks every use of the shot version. To check a single occurrence, add `"only": {"cut": "short", "insert": "b"}` inside `anchor`. The `crop` and `area` fields hold normalized left, top, right and bottom edges. For each match, `hits` gives the frame and sample ranges, visibility and coordinates of the area in the output image. Static rectangular cropping is supported. The `unresolved` array lists reasons for manual review, such as a deleted object, a changed source, a missing map or a frame cut from the sequence. Always check both arrays. Resolving an anchor does not save a comment.

## V2.1 · Requirements for notes and context

1. Capture a consistent snapshot of the current selection with the project ID and revision, position, sample rate, selected ranges and objects, track, cue boundaries and frame time. Refresh the context when the session, selection or position changes. Discard late responses from an earlier session.
2. Assign stable IDs to the scene, shot, source version, cut, specific insert, cue, take and paragraph. Filenames and line numbers can change. For a shared note, store a reference to the shot version and source frame. For a composition change specific to one cut, also record the insert. Keep the author, history, version under discussion, review status and, separately, the accepted text revision. Save these with the project and include them in its backups.
3. Distinguish plain text notes, half-open audio intervals in samples, frames and areas of a frame. Use zero-based numbering. Store drawings in normalized source coordinates [0, 1] and transform them into the frame of the cut. Warn if cropping hides part or all of a drawing. Use a frame or PTS mapping table for speed changes, repeated frames, reverse playback and VFR. If only 1× speed is verified and no reliable map exists for another mode, flag the anchor for manual review.
4. Keep the conversation in a separate client for the first version. Use MCP to control the editor. Consider embedding chat in GPUI through a local App Server after testing how a separate test thread resumes, how reply events arrive and how confirmations work.

## V2.2 · Requirements for previewing changes

Before applying an edit, show every use of the frame and list the affected intervals. For each change, show the current version, proposed version, reason, duration and amount of recalculation needed. Require an explicit choice of scope. A new project revision invalidates the previous preview. Require a fresh check and preserve edits made by others.

- Keep synchronized audio with its reference frame and the narrator's take with its cue. Allow background audio to stay at a fixed time in the film. Move markers and automation only under an explicit rule. If an anchor disappears, require manual review. Never silently substitute the nearest frame.
- Edit a single cue by stable ID after checking the original text. For take comparisons, keep the clean sources and provide loudness-matched A/B playback through the same chain. Let the author audition the edit with adjustable pre-roll and post-roll. Preserve the original speech rate. When durations differ, first suggest using available time in pauses and neighboring shots.
- Apply linked edits in one transaction with a single undo and redo. If any object cannot be prepared, leave all objects unchanged. Preserve recorded takes and sources on rollback. Leave published files untouched. Export voice, background, master and title versions with identical boundaries for verification.
- Graphics may use a separate EffectCraft project for each shot. Before substituting a new version, check the first and last PTS, frame count, color and transparency. When a title changes, recalculate the graphics and the affected part of the composition. Avoid rebuilding the narration and the rest of the scene unnecessarily.

## V2.3 · Requirements for the author panel

Place **Сценарий** (Script), **Кадры** (Frames), **Дубли** (Takes) and **Правки** (Edits) next to the video monitor. In the script, include the fact and its source, narration, pronunciation, performance direction and on-screen text. For frames, include a reference, drawing, motion, duration and composition version. Offer a **Было / Стало** (Before / After) comparison and version selection for each item. Markdown drafts can refer to stable paragraph IDs. Keep one accepted state per block and store proposals separately.

## Testing the editor and reopening the session

In build 0.3, the test harness `tools/lab/engine/test_live_ui.py --workspace --launcher --dpi 2 --montage` passed on a virtual display with the paths to the package supplied. The test added two notes, one through the local API and one by dragging backward with the mouse. It verified that the editor rejected a stale command and invalid coordinates. After a split and reorder, the same area moved from frame 25 to frame 40 (sample 76,800 at 48 kHz). Removing the insert disabled the jump. Both notes survived undo and reopening through Lua. The test checked all 80 frames, eight audio windows and the subtitle transitions in the exported test film. It used virtual JACK and did not measure device latency.

## Acceptance criteria for synthetic data

| Case | Expected result |
|---|---|
| One note on frame 100 at 60p. The full cut starts at 17,549 and uses the source from frame zero. | Frame 17,649, timecode `00:04:54:09`. |
| A second version of the same scene spans [1971, 2131), starting at source frame 54. | Frame 2017, timecode `00:00:33:37`. Source frame 214 is excluded. |
| An edit applies only to the vertical frame. | Only the intended insert changes, even when the same shot appears more than once. A cropped detail is flagged. |
| The previous shot is 12 frames shorter, at 48 kHz and 60p. | Linked events move 9600 samples earlier. Fixed background audio stays in place. Undo restores all original positions. |
| The next take is 700 ms longer. | The difference is 42 frames. Speech is not sped up. |
| The source changes after a comment is opened. | The version must be checked. A stale response leaves the project unchanged. |
| 66 shots and two versions. | Every frame can be traced to its source. Chapter proxies retain the mapping table and original paths. |

The first end-to-end acceptance test should cover one note in two cuts, rerecording a line, auditioning the transition, accepting only part of the change and undoing the linked edits together. After closing the chat and reopening the working copy, check both cuts, the note status, the saved take and the exact positions. Use synthetic timestamps without external generation or network access.
