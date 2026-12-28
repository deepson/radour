# Video editing and synchronization in DAW Lab

**English** · [Русский](video.ru.md) <!-- languages -->

To edit video in the live GPUI window, see the **[V1 guide](../../doc/lab/lanes/gpui-video.md)**. Running `./run.sh --gpui --cut` from the root of the fork links a FilmCraft sequence, the soundtrack in libardour and the dialogue cue log. The internal `daw-video --pipe` channel supports preparing an edit with `conform`, confirming it with `confirm` and rendering the picture with `picture`. Use the [client’s external commands](control.md) or the buttons in the window to control this mode. Export uses the master output from the closed working copy.

The rest of this document covers the standalone editor without `--live`, its protocol and tests of the early prototype.

For short videos, you can already time cuts to music, trim clips, save a FilmCraft edit and export an MP4 with either the original sound or the DAW master bus. **Save the video edit and the audio project separately first.** MP4 export combines the results. The two editors do not yet share a project file or an undo history.

- [Using the editor window](#using-the-editor-window)
- [Command line and video process protocol](#command-line-and-video-process-protocol)
- [What we tested](#what-we-tested)
- [Target architecture](#target-architecture)

## Using the editor window

The **Редактор** (Editor) tab shows a [filmstrip](../../docs/screens/studio.png) with eight thumbnails of the current range. The editor prepares frames one at a time in the background. Click the strip to move the playhead or the button on the left to open the monitor. When you zoom in and move through the timeline, the filmstrip preview may lag until you stop.

Run the commands below from the project root on Linux. Keep `daw-lab` and `daw-video` in the same directory. To build from source, build both packages with a command such as `./dev.sh build --locked -p daw-lab -p daw-video`, then use the executables in the build directory. The `--out` option takes an existing directory. If you omit it, the application writes to the current directory.

```sh
bin/daw-lab --video examples/grid.mp4 --out .
```

1. The **Видео** (Video) panel opens. Click the waveform to seek. Press Space to start or stop playback. Press `F` to follow the playhead in an eight-second window. Wait for the status to read “Готово” (Ready) before editing. Clicking an edit button pauses the transport. If a frame is still rendering, try again once it finishes.
2. Click **Разрез** (Split) with the playhead inside a clip. FilmCraft [splits the available tracks at the playhead](https://github.com/storytold/filmcraft/blob/290cbd5a9b9369947cff1d260be6a20613bfca13/crates/engine/src/commands.rs#L2886-L2895), including the sequence’s own subtitle tracks. The cut snaps to the nearest frame. At a clip boundary, this may produce zero new cuts.
3. Move inside one of the resulting clips and click **Начало здесь** (Start here) or **Конец здесь** (End here). The adapter scans tracks in order and applies `timeline.trim` in `regular` mode to the first video clip that contains the playhead strictly between its edges. Trimming moves the clip edge and may leave a gap on the timeline. If tracks overlap, the panel does not yet let you choose a specific layer.
4. The arrows next to the trim buttons undo and redo FilmCraft edits. The arrows in the editor header apply to the audio project. **Сохранить .fcproj** (Save .fcproj) creates [a copy of the sequence in a FilmCraft project](https://github.com/storytold/filmcraft/blob/290cbd5a9b9369947cff1d260be6a20613bfca13/crates/engine/src/commands.rs#L2129-L2132). Keep the original media files too. To resume editing, pass the path to the new copy with `--video`.
5. Click **MP4 · оригинал** (original) to export the edited sequence with FilmCraft audio. Choose **MP4 · микс** (mix) to replace the soundtrack with the finished DAW master mix. The status shows the new filename. Both options re-encode the video. The `daw-lab --render` command exports WAV only.

### Using a different soundtrack

```sh
bin/daw-lab --video examples/grid.mp4 --wav examples/Etude.wav --out .
```

The `--wav` option sets the audio project’s source in place of the film’s sound. You can now add notes in Piano Roll, adjust the audio and synthesizer levels in the mixer, wait for the mix to update and export with **MP4 · микс** (mix). This replaces all sequence audio from time zero. To keep the original dialogue or ambience, include it in the final WAV. The editor does not automatically mix the external file with the original sound.

**What you hear depends on the source.** Without `--wav`, the application asks FilmCraft for a temporary WAV once, when you open the sequence, provided it contains audio clips and lasts no more than 180 seconds. Otherwise the application generates 48 kHz silence for the duration of the sequence, up to 180 seconds. For a longer film, this also limits the available transport range. If audio extraction fails, the project may fail to open. If the sequence has In/Out marks, the temporary WAV may cover only that range. Check the audio start and duration when reopening the project. The DAW’s [WAV reader](../crates/audio/src/media.rs) supports 1–2 channels, 8–96 kHz and up to 180 seconds. It downmixes stereo to mono as `(L + R) / 2`. Use `--backend silent` to review the video without audio output.

**Check the sound again after editing.** FilmCraft reports the new duration and clip list, but the DAW keeps the audio it loaded and the original audio project duration. After changing clip boundaries, save the `.fcproj` file and reopen it to hear the updated original soundtrack. The `--state` option requires the same audio source as the saved state. If the original audio changes, the identity check may reject the project. When working with a separate music track, keep the source WAV alongside the audio and video projects.

| Comparison | MP4 · оригинал (original) | MP4 · микс (mix) |
|---|---|---|
| Audio | Current FilmCraft sequence, including its mixer | Snapshot of the DAW output including the master fader. The GUI passes a temporary 24-bit mono WAV. |
| Range | The [default FilmCraft range](https://github.com/storytold/filmcraft/blob/290cbd5a9b9369947cff1d260be6a20613bfca13/crates/export/src/run.rs#L11-L26) respects In/Out marks. Audio can extend beyond the video clips. | From zero to the latest end of any video track. In/Out marks do not limit this export. Excess audio is trimmed. |
| Current adapter checks | Unused path, result object and nonempty file. The response may include `offlineMedia`. | Also checks that all media are available. The GUI waits for the mix to update and rejects a mix that clips or falls short by more than 1 ms. |
| Saving | Renders directly to the specified unused path. | Renders in a temporary directory next to the destination, then creates the final file with a hard link. This fails on filesystems without hard link support. |

The GUI checks the full `Sequence::duration()`, including audio and titles. It may require a WAV longer than the video itself. For precise comparisons, start the audio at zero, account for gaps and leave room for rounding the duration to the frame grid. The adapter rejects a request if the filename is already in use. For regular exports and project saves, checking that the path is free before writing does not prevent a race with another process. Use a dedicated working directory.

### SRT and the region list

Load an external SRT file with `bin/daw-lab --video examples/grid.mp4 --srt examples/grid.srt`. The options `--srt` and `--state` are mutually exclusive. The [importer](../crates/core/src/subtitles.rs) supports UTF-8, a BOM, line breaks and overlapping intervals with millisecond timestamps. It accepts up to 10 000 entries within the audio range and an input text file of up to 8 MiB. It skips entries outside the audio project and trims those that extend past the end.

Active lines appear **below the picture**. Line breaks collapse and a slash separates overlapping cues. These are DAW regions. They are neither added to the `.fcproj` file nor burned into the MP4. The [region list](../crates/desktop/src/ui.rs) on the right highlights entries. Press `/`, type part of a line and press Enter to jump to the first match. Esc clears the search. Selecting a row moves the playhead to the start of the corresponding region. Selecting embedded translations from the container, full ASS markup and a separate floating monitor are still planned.

## Command line and video process protocol

The [daw-video adapter](../crates/film/src/main.rs) can run without the DAW interface. Supply unused output paths. Each invocation opens its own instance of the sequence.

```sh
bin/daw-video examples/grid.mp4
bin/daw-video examples/grid.mp4 --cut 1.5 --trim-out 3 --save grid-cut.fcproj --mp4 grid-original.mp4
bin/daw-video grid-cut.fcproj
```

The options `--cut`, `--trim-in` and `--trim-out` each take a time in seconds with a decimal point. The program processes options from left to right. Use `--wav NEW.wav` for a separate audio file. At the end, the program prints sequence information. To replace the soundtrack, use the `mix` operation in `--pipe` mode.

### Example with --pipe

```sh
bin/daw-video examples/grid.mp4 --pipe <<'REQUESTS'
{"op":"info"}
{"op":"split","frame":72000,"rate":48000}
{"op":"trim","edge":"out","frame":144000,"rate":48000}
{"op":"save","path":"grid-edit.fcproj"}
{"op":"mix","wav":"examples/Etude.wav","path":"grid-music.mp4"}
{"op":"info"}
REQUESTS
```

Here, `frame` is the **audio sample index** and `rate` is the number of samples per second. The entire batch shares one session in memory. The supported operations are `info`, `frame`, `split`, `trim`, `undo`, `redo`, `save`, `wav`, `mp4` and `mix`. For `mix`, the caller supplies a prepared WAV. Direct calls bypass the GUI checks for master bus level and duration.

Each newline-terminated JSON request returns one header line, either `{"ok":true,"result":{...},"bytes":0}` or `{"ok":false,"error":"..."}`. Immediately after a successful header, read exactly `bytes` bytes. For a request such as `{"op":"frame","width":800,"frame":72000,"rate":48000}`, the payload is a tightly packed BGRA8 array with no extra delimiter. For other operations, the size is zero. Clients must check every response. Processing continues with the next line after an error. The session exit code alone does not establish that every operation succeeded.

### Example with --batch

```sh
bin/daw-video --catalog
bin/daw-video examples/grid.mp4 --batch <<'REQUESTS'
{"op":"execute","id":"sequence.inspect","params":{}}
{"op":"execute","id":"sequence.addEditAllTracks","params":{"time":381024000000}}
{"op":"info"}
REQUESTS
```

Local `--batch` mode adds `execute`, which calls a FilmCraft command by ID. The internal `time` parameter uses FilmCraft ticks, so 381 024 000 000 means 1.5 s. In this example, the edit stays in memory and is lost on exit. To save it, add the line `{"op":"save","path":"grid-batch.fcproj"}` before ending the session.

**Run only trusted command batches.** The `execute` operation also exposes file commands. Calling them directly bypasses the high-level adapter’s path checks. This operation is unavailable in `--pipe`. The `--pipe` mode itself can read and write local files and is unsuitable for network access. The [Lua and MCP interface](control.md) provides the `view.show` panel selection command and controls the shared transport. It does not automatically expose the FilmCraft catalog.

## What we tested

| Test | Result and limits of the evidence |
|---|---|
| Editing [grid.mp4](../examples/grid.mp4) in GPUI at 480 × 270, 24000/1001 fps | We requested a split at 1.5 s, or sample 72 000 at 48 kHz, then trimmed the end to 3 s. After saving and reopening the `.fcproj` file, the sequence contained two video clips. |
| Inspecting the resulting MP4 with ffprobe | The H.264 video stream lasted 3.003 s and the AAC audio stream lasted 3.008 s. For 72 video frames, `72 × 1001 / 24000` gives exactly 3.003 s. The 5 ms difference in stream lengths is not a measurement of sync error at the device output. |
| Replacing the soundtrack in `--pipe` using `op: mix` with [Etude.wav](../examples/Etude.wav) | A comparison of the spectra confirmed that the new mix differed from the original sound. We also clicked both MP4 buttons in GPUI and obtained two separate files. |
| `--catalog` | The pinned revision listed 793 commands. We verified catalog retrieval. The count alone says nothing about whether each command runs, how fully the GUI supports it or whether it is suitable for remote control. |

## How the current video pipeline works

The [video module’s Cargo.toml](../crates/film/Cargo.toml) pins [FilmCraft revision 290cbd5](https://github.com/storytold/filmcraft/tree/290cbd5a9b9369947cff1d260be6a20613bfca13). The module uses FilmCraft’s engine, time, codec and platform libraries. The [GPUI panel](../crates/desktop/src/ui/workstation.rs) is part of the DAW. You can build and run the setup described here without FFmpeg or libass. Using ffprobe to inspect an exported file does not make it a dependency of the video engine.

1. At [startup](../crates/desktop/src/main.rs), the DAW launches a separate process through [Video::open](../crates/desktop/src/video.rs). For `.fcproj` projects it uses `file.open`. For ordinary media files it uses `file.import` and `file.newSequenceFromClip`. FilmCraft selects the active sequence. The GUI has no separate sequence selector. The initial metadata query and WAV preparation run before the window opens and may take some time.
2. The communication thread handles one operation at a time. While the “Видео” (Video) tab is open, the UI requests frames up to 800 pixels wide. The adapter limits the requested width to 32–1920 pixels and the height to 1080 pixels without upscaling the source. The DAW transport supplies the position. The child process [renders the picture using `try_render_program_at`](https://github.com/storytold/filmcraft/blob/290cbd5a9b9369947cff1d260be6a20613bfca13/crates/engine/src/lib.rs#L1784-L1808). This path composites on the CPU, snaps the request to a sequence frame and includes FilmCraft’s own titles. The UI calls `drop_image` when replacing an image.
3. The [FilmCraft clock](https://github.com/storytold/filmcraft/blob/290cbd5a9b9369947cff1d260be6a20613bfca13/crates/time/src/lib.rs#L1-L15) runs at 254 016 000 000 ticks per second. The adapter computes `floor(frame × 254016000000 / rate)` using `i128` and checks for overflow when converting to `i64`. To skip duplicate requests, GPUI still calculates `floor(frame × fps / rate)` using `f64` and the sequence frame rate. With 24000/1001 input, a split requested at 1.5 s rounds to the boundary after 36 complete frames, at 1.5015 s.
4. To replace the soundtrack, `mixed_export` creates a separate session and copies the project on first write using `Arc::make_mut`. In the copy, it disables automatic ingest processing, audio tracks and subgroups, and resets solo states, sends, automation and master effects. Muting alone would leave [pre-fader sends](https://github.com/storytold/filmcraft/blob/290cbd5a9b9369947cff1d260be6a20613bfca13/crates/render/src/mixer.rs#L24-L27) active. It places the WAV at time zero with [timeline.place on a new audio track](https://github.com/storytold/filmcraft/blob/290cbd5a9b9369947cff1d260be6a20613bfca13/crates/engine/src/sequence_tools.rs#L899-L931). The original sequence and its history remain intact.
5. [FilmCraft export](https://github.com/storytold/filmcraft/blob/290cbd5a9b9369947cff1d260be6a20613bfca13/crates/engine/src/export_tools.rs#L735-L774) runs with `wait=true`. New frame requests and commands for that process wait for the response. FilmCraft’s source shows that [export reads full-resolution sources](https://github.com/storytold/filmcraft/blob/290cbd5a9b9369947cff1d260be6a20613bfca13/crates/engine/src/export_tools.rs#L599-L615). Setting `DAW_HW_VIDEO` to any value, even `0`, requests registration of platform acceleration. This alone does not confirm that the codec actually uses hardware acceleration.

The current IPC protocol lacks request generation IDs, timeouts and automatic process recovery. A rapid seek may briefly display a stale frame. Terminating the process before saving loses in-memory edits. Support for specific codec profiles, variable frame rate (VFR), long projects, HDR and hardware decoders needs testing on the target systems.

## Target architecture

**The remaining sections describe requirements for future releases.** They cover music editing, syncing to picture, dialogue, titles and sound design. Item 4 of the original request was incomplete. We’ve assumed it called for a separate subtitle log with search, highlighting and navigation.

The intended workflow starts with importing a file or selecting a specific sequence in a FilmCraft project. The user chooses the video, audio tracks and subtitles and anchors the start of the program to a sample, bar or marker. The editor should support preview during indexing, switching translations without reprocessing video, stepping by frame or musical grid, looping with pre-roll, an embedded monitor and a window above the mixer. The source frame rate must never force a change to the project’s timecode format or audio sample rate.

## Lessons from Ardour 9.8

The [import dialog](https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/gtk2_ardour/add_video_dialog.cc#L73-L78) already has a setting for matching frame rates. When the rates differ, the [timeline](https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/gtk2_ardour/video_timeline.cc#L458-L514) can issue a warning or change the timecode format. Projects therefore do not always require matching rates.

Keep video anchored to the session and decoding separate from recording. Ardour’s [manual monitor positioning](https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/gtk2_ardour/video_monitor.cc#L490-L549) and [thumbnail calculations](https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/gtk2_ardour/video_timeline.cc#L320-L398) expose a limitation for variable frame rate footage. Both derive frame numbers from a single rate. In the expanded integration, the monitor, thumbnails, source-frame stepping and jumps from the log should share a table of frame presentation timestamps (PTS) with an explicit conversion to the FilmCraft sequence timebase.

## Component boundaries

| Component | Responsibilities and constraints |
|---|---|
| Project core | Serialize the binding, source and stream IDs, and cue delays. Use integer sample positions. Keep the core independent of decoders, GPUI and window handles. |
| Audio engine | Publish a timestamped transport snapshot using preallocated memory. The audio callback must never allocate memory, wait for IPC, call a decoder or notify a window. |
| Media coordinator | Read snapshots, predict presentation times, coalesce requests and validate responses outside the audio thread. Route seek commands through the regular transport. |
| `daw-video` process | Manage the FilmCraft session and edits, container, index, decoding, compositing, subtitles, proxy creation and export. Use separate read contexts for playback and background tasks. Allow restarts without losing the audio session. |
| GPUI | Display a single model in a panel or window and handle layout, the log and commands. Scrolling must never control audio. |

**Use FilmCraft as the primary engine.** The `filmcraft_engine::Session` instance in the `daw-video` process should own the sequence. Start with the engine’s registered commands and editing model. Add versioned DAW operations with explicit types and a limited set of arguments. For a clip edit, pass the sequence, track and clip IDs, the expected revision and the edit mode. Check locks, linked audio and video, available media beyond the clip boundaries and any change in duration. On conflict, show the differences, fetch the current state and let the user retry. Integrate Lua and MCP through the [DAW command registry](automation-api.md). Allow only verified operations because raw `execute` exposes additional file operations.

**Store audio and video in one project.** Keep immutable snapshots of the FilmCraft edit alongside the audio project and a binding manifest. The manifest should include relative paths, checksums, the sequence ID and revision, the anchor and the selected mode for following edits. By default, music should stay in place while the user adjusts the picture. In linked editing mode, selected audio regions, MIDI, envelopes and text should move with the clip. Before committing, list the shifts, tempo map conflicts and affected takes. If any part fails during preparation, keep the last consistent pair of snapshots. Support grouped undo, crash recovery and opening the project without video when its source is unavailable.

**Mixing and export** should let users choose the range, output rate and format, subtitle handling and audio option. Support the original soundtrack, replacement with a new master and explicit mixing of several tracks. Specify channel order and mapping for multichannel output. Report duration, truncated tails, clipping and unavailable sources. Run lengthy operations on a sequence snapshot with progress reporting and cancellation. Check codec availability before export. Publish the result only after verifying the streams and file integrity. Provide a safe fallback on filesystems without hard links. Preserve any existing file if the operation is interrupted.

**Evaluate optional libraries for future releases.** For unsupported source codecs, consider adding an FFmpeg decoder through [MediaPool](https://github.com/storytold/filmcraft/blob/290cbd5a9b9369947cff1d260be6a20613bfca13/crates/engine/src/media_pool.rs#L404-L419). Use libass for full ASS rendering. This approach requires a thin FFI layer around libavformat, libavcodec, libavutil, libswscale and libass. First verify the need with test files. Leave editing decisions, compositing and export to FilmCraft. Assign each C context to a single thread and release its resources on cancellation. FFI pointers must never cross the IPC boundary.

**Keep the diagnostic reference setup out of the distribution.** Use [libmpv](https://github.com/mpv-player/mpv/blob/master/include/mpv/client.h) with audio, user scripts and user configuration disabled. Use the [Render API](https://github.com/mpv-player/mpv/blob/master/include/mpv/render.h) for integration and [asynchronous seek with absolute+exact](https://mpv.io/manual/master/#command-interface-seek) for verification. The update callback should only signal the render thread. Drain the event queue. If rendering subtitles with libass, disable mpv subtitles too. The advantage is quick playback startup, including with hardware decoders. The costs include synchronizing the player’s independent clock with the DAW, checking the actual PTS displayed after each seek and indexing the log separately. Avoid seeking on every GPUI tick. Keep this option for comparisons under identical tests without requiring a second media stack in the distribution.

### Storage and communication contract

The next protocol version should extend the existing JSON and BGRA exchange. The messages below are design sketches. First test timestamps and rejection of stale replies with an in-memory test transport, then add compatibility to the local IPC layer.

```text
VideoBinding = { asset_id, stream_id, sequence_id, sequence_revision, clip_id?,
                 anchor_sample, media_origin_q, trim_range_q? }
SubtitleBinding = { source_id, stream_id?, language?, delay_q, encoding?, enabled }
Clock = { epoch, sample_at_output, monotonic_ns, project_hz, rate_q, state }
FrameRequest = { epoch, request_id, binding_revision, target_q, size_px, mode, deadline_ns }
FrameReady = { epoch, request_id, binding_revision, pts_q, end_q, rendered_at_q,
               slot, generation, width, height, stride, pixel_format, quality }
FrameRelease = { slot, generation }
Cue = { id, start_q, end_q, read_order, layer, actor?, style?, plain_text, raw_ref }
```

- The `_q` suffix denotes a signed rational value with a positive denominator. Record the unit explicitly. Messages express times in seconds. The index also retains the original PTS values and each stream’s timebase.
- Store a portable source reference, checksum, bindings and selected track in the project. When matching streams again, consider the stream type, language, title, codec and header fingerprint. Let the user choose if a replacement is ambiguous. Keep window coordinates, display compensation and the cache path local to each machine.
- At startup, negotiate the protocol version, codec set, pixel formats and buffer sizes. Limit message length. Use three shared-memory slots per monitor, with the cycle `free → writing → ready → reading → free`. Check the generation, bounds and potential overflow of `stride × height`. Release a slot after copying or after the GPU confirms completion. If all slots are busy, drop stale video requests.
- Import the original audio as PCM onto a regular project track, preserving its offset and accounting for codec priming. Resample audio when the rates differ. The monitor stays silent unless an audio track is selected. The video process must never open the audio device.

## A common project timeline

Distinguish three timebases. Audio uses samples. FilmCraft edits use ticks and the sequence’s discrete frame grid. Source video uses the presentation timestamps of a particular stream. The editing grid needs a nominal frame rate. In a VFR source, the intervals between frames vary. Even perfect PTS detection cannot turn a sequence on a fixed grid into a VFR export.

Let `S` be the position in project samples, `Fs` the project sample rate and `S0` the sample that anchors point `P0` on the container’s shared timeline. Choose a common zero after applying the container’s edit lists. Preserve the original track offsets, including negative timestamps. Resetting each stream to zero at its first packet would erase the pause before the first cue and any audio offset.

```text
t_media(S)      = P0 + (S − S0) / Fs
t_subtitle(S)   = t_media(S) − D
S_cue(start)    = S0 + ceil((start + D − P0) × Fs)
frame_at(t)     = i, if PTS[i] ≤ t < PTS[i+1]
```

These formulas apply to a single clip at 1× speed. For a project with multiple clips, first convert the position to sequence ticks. For each active clip, apply the inverse transform, accounting for `clip.start`, `source_in`, speed, reverse playback and frame holds. Two pictures may be visible during a transition. FilmCraft determines layer order and blending. Distinguish source subtitles from subtitles for the entire edit. Subtitles attached to a clip move with it. A separate project text track stays on the shared timeline.

By default, an external subtitle file measures time from the start of the program. First convert its timestamps to the container’s shared timeline. A positive delay `D` makes the text appear later. For example, if the program starts at 10 s in the session, a cue at 3.2 s with a delay of +150 ms gets a marker at 13.35 s, or sample 640 800 at 48 kHz. A video delay on a separate display does not move the marker.

The [core](../crates/core/src/lib.rs) includes a `video_index` lookup helper that uses integer microseconds. The panel currently requests frames in FilmCraft ticks. When integrating the PTS index, check the last frame’s end separately. For comparisons, use reduced fractions and checked `i128` arithmetic or [FFmpeg’s rescaling functions](https://ffmpeg.org/doxygen/trunk/group__lavu__math.html). Round only once when converting between representations. At 48 kHz and 24000/1001 fps, one frame spans 2002 samples. At 30000/1001 fps, a frame spans 1601.6 samples and the boundary after five frames falls at exactly 8008. Adding rounded durations causes drift. The SMPTE format, including drop-frame, affects timecode labels and input. For VFR, also show the source frame number and actual timestamp.

### Decoding and seeking

First compare FilmCraft’s normal output with a sequential reference decode. The accuracy requirements below apply to all decoders. Specific FFmpeg functions apply only to a future fallback.

1. Read the [stream descriptions](https://ffmpeg.org/doxygen/trunk/structAVStream.html). Distinguish the decoding timestamp (DTS) from the presentation timestamp [AVFrame.pts](https://ffmpeg.org/doxygen/trunk/structAVFrame.html). Use units consistent with the decoder. If PTS is missing, use `best_effort_timestamp` in stream units and mark it as an estimate. If both timestamps are missing, offer a reconstruction clearly labeled as approximate. Do not claim frame accuracy for damaged media.
2. Index frames in presentation order and link each frame to the preceding random access point. For duplicate PTS values, preserve the order and show the last frame at that timestamp. Split the index into sections at timeline discontinuities. Determine the end of the last frame from its duration, then from the stream end, using a labeled estimate only as a last resort. Show black outside the picture range. Step forward or backward to the next distinct timestamp in that direction.
3. During sequential playback, keep a short queue of upcoming frames. To seek outside the queue, call [av_seek_frame](https://github.com/FFmpeg/FFmpeg/blob/master/libavformat/avformat.h#L2400-L2471) to move back to a suitable keyframe, flush the decoder with `avcodec_flush_buffers` and read forward to the target interval. If an open GOP lacks reference frames, retry from an earlier position. Follow the [send/receive protocol](https://ffmpeg.org/doxygen/trunk/group__lavc__encdec.html), including handling EAGAIN and draining delayed B-frames at the end.
4. Change `epoch` on seeks, direction changes, source changes and loop wraparound. During a drag, keep only the latest request. A quick thumbnail is acceptable if the editor clearly labels it as a draft. Always confirm the exact frame on mouse release. Discard late responses from an older epoch or revision and return their buffers. During playback, accept a ready frame if its interval still covers the target time. Before the loop ends, prepare the beginning in a separate queue.
5. Use local files that support random access. If a source cannot be indexed, show the available ranges and offer to create a proxy. Report distinct reasons for an unsupported codec, a protected file or a missing video stream, naming the stream. Determine codec support from the build and an actual decoding test.

### Synchronization during recording

A transport snapshot pairs the **audible sample** with its output time on a monotonic clock. The engine accounts for device buffering and graph latency compensation once. The video module predicts the sample at the next physical display refresh from the difference between monotonic timestamps and the transport speed. Include any calibrated extra display latency in the prediction once. For the manual “Показывать позже на N мс” (Show N ms later) setting, subtract N milliseconds from the target movie time for both picture and overlays. This adjustment must leave saved take boundaries unchanged.

Keep the target fixed while paused. If the hardware clock reference is lost, use an estimate with an accuracy indicator. Reestablish the reference after a device change, system resume or a jump in the external transport. Skip late frames without slowing down audio. If the delay persists, show the lag in the editor status and suggest a proxy. The follow animation should interpolate only the timeline viewport. Use transport time to select the playhead position, active log entries and frame even during the animation.

## Full ASS and SRT support in future releases

[FilmCraft already imports caption tracks](https://github.com/storytold/filmcraft/blob/290cbd5a9b9369947cff1d260be6a20613bfca13/crates/engine/src/captions.rs#L290-L312). Coordinate these with DAW regions while keeping the display, log and export options independent. Prevent duplicate rendering when the same text appears in both the sequence and the editor. Let users switch between embedded and external tracks by language, title and ID, adjust the delay in milliseconds and hide subtitles without re-encoding. For export, offer a separate file, a track in a compatible container or an explicit option to burn subtitles into the picture. Highlight the chosen format’s limitations before rendering starts.

Script editing, translation and text review remain separate tasks. The criterion for ASS compatibility is reproducible output from a reference [libass](https://github.com/libass/libass/blob/master/libass/ass.h) build with fixed fonts, settings and dimensions. Document [differences between ASS implementations](https://github.com/libass/libass/wiki/ASS-File-Format-Guide). Pixel-for-pixel agreement with every version of VSFilter is not guaranteed.

| Source | Import and preservation |
|---|---|
| External ASS | Keep the original bytes. After checking the encoding, pass the entire document to `ass_read_memory`. Preserve headers, styles, Format, Dialogue, Comment and their order. Account for centisecond precision in external files. |
| [Matroska S_TEXT/ASS](https://www.matroska.org/technical/subtitles.html) | Pass the CodecPrivate header through `ass_process_codec_private`, then each packet through `ass_process_chunk` with the container timestamp and duration in ms. Preserve ReadOrder and Layer without rounding to centiseconds. |
| [External SubRip](https://www.loc.gov/preservation/digital/formats/fdd/fdd000569.shtml) | Support a BOM, UTF-8, UTF-16 with a BOM, a Windows-1251 option with preview, CRLF and LF, multiline text, milliseconds, overlaps and gaps in numbering. Report the block number and reason for each malformed block. |
| Matroska S_TEXT/UTF8 | The packet contains the text. Read timing and duration from the container. Use the same display path as SRT. There is no external file block number. |

For SRT, build libass events in memory. Convert line breaks, italics, bold, underline and color with a restricted markup parser and test nested formatting. Escape literal braces and ASS command sequences. Never execute arbitrary markup. Keep the original source even when it contains unknown extensions. Treat MP4 mov_text, WebVTT and bitmap PGS as separate formats. OCR is outside this phase.

For **ASS rendering**, load validated fonts from [Matroska attachments](https://www.matroska.org/technical/attachments.html) using `ass_add_font` before configuring the renderer’s fonts, without installing them in the OS. List font substitutions and missing glyphs. Support PlayRes, LayoutRes, YCbCr Matrix, positioning, masks, vector drawings, animation, karaoke, outlines, shadows and overlaps. Required tests cover `\pos`, `\move`, `\clip`, `\t`, `\k`, `\fad` and `\p`. Use the original stored dimensions, pixel aspect ratio and final picture rectangle excluding any outer bars. Check coordinates before and after scaling for rotated and anamorphic frames. Lower proxy resolution must leave the subtitle coordinate system unchanged.

Call `ass_render_frame` using subtitle time in milliseconds, including updates during a single long VFR frame. Process the `ASS_Image` list in order, accounting for clipping, `stride` and the usable width of the final row. Alpha equals mask coverage multiplied by `(255 − (color & 255)) / 255`. Finish blending before the next render call. When parameters remain unchanged, use the libass change flag. While paused, redraw on changes to dimensions, delay, track or font.

### Cue log and navigation

Build a separate interval index for each track using `[start, end)` ranges and the maximum end time in each subtree. After a seek into the middle of a long cue, restore all active events, including those that began before the keyframe. For embedded subtitles, read packets in a separate pass and build the full libass track. Mark unverified ranges until the pass finishes. Seeking the video must preserve the completed track. If a duration is missing, label the provisional estimate and recalculate it after indexing.

- Use a virtualized table to show start, end, role from the Name field, style and text. Highlight all active rows. Leave the role blank when absent. Preserve stable ordering for identical timestamps. Display times on the project timeline with the delay applied.
- Search a separate text representation using case-insensitive Unicode comparison. Decode line breaks and exclude vector drawings and formatting commands. Make the original ASS available in the details view. Hide comments by default and offer a separate search for them.
- In the standalone log, a single click selects a row, Enter seeks with configurable pre-roll and a double-click starts auditioning. Default to two seconds of pre-roll. When several rows are selected, loop their combined range. Add role and style filters. Keep all boundaries within the project range. During recording, allow searching and selection but block seeks and loop changes with an explanation.
- Manual scrolling and searches pause automatic log scrolling until the user chooses “Следить” (Follow). Changing a list filter must leave the monitor picture unchanged. The log stays available when subtitles are hidden on the picture.

## Proxies, caching and resource use

First test [FilmCraft’s built-in proxy system](https://github.com/storytold/filmcraft/blob/290cbd5a9b9369947cff1d260be6a20613bfca13/crates/engine/src/proxies.rs#L836-L862). The catalog includes its `media.createProxies`, `media.attachProxies` and `media.toggleProxies` commands. The DAW’s embedded panel does not yet manage the proxy queue. The goal is to keep the picture available throughout background optimization. Start by reading the original directly. Offer proxies on request or when seeks frequently exceed the time budget. By default, prioritize the area around the playhead and the active loop. Process the entire sequence next if the user selected that mode.

| Option | Benefit | Cost |
|---|---|---|
| Original with a short buffer | Available immediately, with all detail intact | A random seek within a long group of pictures requires decoding from a reference point. |
| Segments of independent JPEG frames at 540p or 720p | Predictable access to individual frames and quick recovery of a partial cache | Disk usage and artifacts on small text |
| Short-GOP proxy | Less storage than individual frames at similar quality | Higher seek latency and more complex frame order verification |

If the built-in proxies fall short on latency or fail to preserve the PTS map, test independent frames in 2–5 s segments with an offset table. Store the source frame number, PTS and interval end for each entry. Never insert or drop frames or force them onto a uniform frame grid. Store pictures without subtitles, audio or window decorations. At 24 fps and an average of 50 KiB per frame, one hour takes about 4.1 GiB. Show an estimate based on a sample segment and let the user set a quota.

Include the source content hash, stream ID, range, index and decoder versions, dimensions and color conversion profile in the segment key. While the hash is being calculated, allow a temporary cache specific to the open file. Write a temporary segment first, verify the table and checksum, then publish it with an atomic rename. On corruption, read the original and rebuild only the affected segment. Use LRU eviction for segments that are not in use. Changing the SRT file, window position or timeline anchor must leave the cache valid.

Start with SDR conversion, accounting for the color matrix, signal range, rotation and pixel aspect ratio. HDR requires separate PQ/HLG-to-SDR conversion verified against reference samples. Until then, warn about preview limitations. Enable hardware acceleration only after comparing it with software decoding. Keep a software fallback for device loss.

Pause proxy creation and scheduled cleanup while recording. Limit decoder threads, disk reads and memory use. Under resource pressure, first disable prefetching and reduce resolution. Stop caching immediately on ENOSPC. Reserve free space for audio recording. For final export, read the original media and verify that all sources are available.

## Embedded monitor and floating window

Extend the existing panel with one `Monitor` model and one frame receiver that can switch display targets. In embedded mode, use a regular GPUI panel element that preserves the aspect ratio. In floating mode, use a separate window with a transparent background and no title bar, buttons or persistent controls. Default to a corner radius of 12 logical pixels and round the entire composition. Let users drag the picture to move the window, drag its edges to resize it and double-click to return it to the panel. Offer the same commands in the “Вид” (View) menu, the context menu and configurable keyboard shortcuts. Leave recording shortcuts with the editor. Exclude transparent corners from the input region where possible.

Check the pinned version of [GPUI 0.3.0](https://docs.rs/gpui/0.3.0/gpui/struct.WindowOptions.html). In the [surface source code](https://github.com/zed-industries/gpui/blob/531fd5df2f7fb9c6f8406f885c5254dfa5755ba9/crates/gpui/src/elements/surface.rs#L1-L37), the CVPixelBuffer constructor is available only on Apple platforms. The first portable approach should therefore use a prepared BGRA frame, [RenderImage](https://github.com/zed-industries/gpui/blob/531fd5df2f7fb9c6f8406f885c5254dfa5755ba9/crates/gpui/src/assets.rs#L42-L70) and [paint_image with cleanup of old images](https://github.com/zed-industries/gpui/blob/531fd5df2f7fb9c6f8406f885c5254dfa5755ba9/crates/gpui/src/window.rs#L5917-L6062). Check texture size limits and verify that the atlas does not keep growing. Request a redraw when a frame is ready and check whether inactive windows are throttled. Avoid continuous redraws while paused.

Copying BGRA frames once at 720p60 requires about 221 MB/s. At 4K60, it takes about 1.99 GB/s. Scale frames to the output dimensions in the worker process. If measurements show a bottleneck, add shared texture imports via IOSurface, D3D11 or DMA-BUF, with explicit synchronization and release acknowledgments. This may require changes to the GPUI renderer. Before starting, check whether the target version supports the required operation.

### Native window capabilities

| Platform | Implementation and limits |
|---|---|
| macOS | Use a borderless NSPanel with nonactivatingPanel, hidesOnDeactivate=false and the [floating level](https://developer.apple.com/documentation/appkit/nswindow/level-swift.property). Test [fullScreenAuxiliary](https://developer.apple.com/documentation/appkit/nswindow/collectionbehavior-swift.struct/fullscreenauxiliary), Spaces and switching active applications separately. |
| Windows | Use a borderless window and [SetWindowPos with HWND_TOPMOST and SWP_NOACTIVATE](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setwindowpos). Use HWND_NOTOPMOST to unpin it. [DWM rounded corners](https://learn.microsoft.com/en-us/windows/apps/desktop/modernize/ui/apply-rounded-corners) have limitations with per-pixel transparency and window regions. Use a custom mask if needed. |
| Linux X11 | Check support for [EWMH ABOVE](https://specifications.freedesktop.org/wm/latest/ar01s05.html) and request it when the user enables pinning. Check the window manager’s response. [WM_TRANSIENT_FOR in GPUI](https://github.com/zed-industries/gpui/blob/531fd5df2f7fb9c6f8406f885c5254dfa5755ba9/crates/gpui_platform_linux/src/linux/x11/window.rs#L633-L650) establishes the parent relationship. Transparent corners require an active compositor. |
| Linux Wayland | [GPUI Floating](https://github.com/zed-industries/gpui/blob/531fd5df2f7fb9c6f8406f885c5254dfa5755ba9/crates/gpui_platform_linux/src/linux/wayland/window.rs#L264-L272) calls set_parent. [xdg-shell](https://wayland.app/protocols/xdg-shell) supports parent relationships but lacks portable commands for global pinning and absolute positioning. The user initiates moves and resizes via a seat and serial. The compositor has the final say on [decoration mode](https://wayland.app/protocols/xdg-decoration-unstable-v1). For KDE, offer a separate app_id and a [KWin Keep Above rule](https://docs.kde.org/stable_kf6/en/kwin/kcontrol/windowspecific/attributes.html). |

Show the actual capability as “Поверх приложений” (Above other applications), “Поверх редактора” (Above the editor) or “Зависит от оконного менеджера” (Depends on the window manager). A rectangular window is acceptable if rounded corners are unavailable. If a display is disconnected, return the monitor to the panel or move the window into the visible area. Test different DPI scales and displays with negative coordinates.

## Operation and distribution

Treat input containers, fonts and subtitles as untrusted. Pass only approved local files. Block network protocols and arbitrary access to nested paths. Limit resolution, attachment sizes, event count, parsing time and process memory. If the video process crashes, release the slots and keep recording active. Allow one automatic restart outside recording mode. After a second failure, offer to open the project without video. Include library versions, available decoders, selected stream, PTS, epoch, lag, cache hit rate and font substitutions in diagnostics. Exclude dialogue text and full paths from exported reports by default.

Before release, record versions and build options in the dependency inventory. For the current video module, cross-check the [FilmCraft manifest](https://github.com/storytold/filmcraft/blob/290cbd5a9b9369947cff1d260be6a20613bfca13/Cargo.toml#L6-L15), [NOTICE](https://github.com/storytold/filmcraft/blob/290cbd5a9b9369947cff1d260be6a20613bfca13/NOTICE), [asset licenses](https://github.com/storytold/filmcraft/blob/290cbd5a9b9369947cff1d260be6a20613bfca13/ATTRIBUTION.md) and the dependencies from [Cargo.lock](../Cargo.lock) that actually ship. FilmCraft lists a choice of MIT or Apache-2.0 for its source code. Account for asset, font and codec licenses separately. The following points apply to potential additional components.

- For a build with LGPL components, use [FFmpeg](https://ffmpeg.org/legal.html) shared libraries built without GPL or nonfree components. Check external codecs and the licenses for the actual configuration. Provide notices, corresponding source code and a way to replace the libraries as required by the applicable terms. Check patent requirements separately for each distribution region.
- [libass](https://github.com/libass/libass/blob/master/COPYING) uses the ISC license. Retain the notice and check transitive dependencies. Do not repackage fonts from a user’s MKV file in the distribution.
- A GPL-compatible distribution can include GPL components if it meets the terms for the entire bundle. [mpv](https://github.com/mpv-player/mpv/blob/master/Copyright) builds with GPL support by default. A build with `-Dgpl=false` requires a separate review of the included libraries. The libmpv header license does not determine the binary’s license. Process isolation improves reliability and does not by itself grant distribution rights.

## Implementation and test plan

1. **Improve integration reliability.** Add progress reporting and cancellation, linked audio and sequence snapshots, audio refresh after edits, target clip and sequence selection, diagnostics for missing sources and output path protection. Run the same scenarios in the GUI and CLI.
2. **Support the transport in long projects.** Replace the full in-memory WAV with a streaming source. Add multichannel audio, controls for anchoring video to the session, request generations and controllable test clocks. Verify synchronization, seeking and process recovery after a failure.
3. **Implement subtitles and the cue log.** Support both formats in external files and containers, fonts, track switching and a separate log. Compare snapshots with the libass reference output.
4. **Develop window support and acceleration.** Separate work on native picture-in-picture (PiP) adapters from background caching. Then repeat measurements on every platform. Compare hardware decoders with the software path and test recovery after failures.

### Acceptance tests

The figures below are future acceptance criteria. For current results, see [What we tested](#what-we-tested). Record the CPU, GPU, OS, display, storage device, audio buffer size and exact versions of the test files. For comparisons, use the same project, 48 kHz, a 128-sample buffer, a local SSD, a 60 Hz display and a 720p preview.

| Test | Acceptance criterion |
|---|---|
| Editing to the musical grid, tempo changes, overlapping clips and locked layers | Boundaries and links match expectations. With music independent of picture, the entire MIDI part is identical before and after the video edit. Undo and reopening restore both documents. |
| Exporting two MP4 files with master bus automation, a pre-fader send and In/Out marks | Use distinct test tones to check that no original audio leaks into the replacement track. Compare ranges, channels, the onset of the first attack and the tail. Source checksums remain unchanged. |
| Interrupted export, low disk space, a filename already in use, unavailable media and a volume without hard links | No false success message, overwritten output from another operation or damage to the saved project. |
| CFR at 24000/1001, 25 and 30000/1001 fps, and VFR with long frames, B-frames, an edit list and stream offsets | At 10 000 random positions, the source frame number matches a sequential reference decode. Test one sample before and after boundaries, the first frame and the end of the file. |
| Two hours of playback with test flashes and audio impulses | Measure actual output with a common capture device, for example using a photodiode and audio loopback. After calibration, the 99th percentile of absolute error is ≤ one display refresh period plus one audio buffer. No offset accumulates from start to finish. |
| A series of 1000 seeks and 100 loop iterations | With a warm proxy cache, the 95th percentile of the time from mouse release to the exact frame is ≤ 100 ms. For originals, publish cold and warm latencies separately by codec and GOP length. Zero frames from a previous epoch are accepted. |
| Cyrillic ASS and SRT, line breaks, karaoke, two simultaneous voices, embedded fonts and an external delay | Compare regions and alpha masks with the reference at the start, midpoint, just before the end and at the exact end. Repeat after seeking and enabling proxies. The index and display agree on which cues are active. |
| A log with 100 000 events | After indexing, the 95th percentile of the time to filter and show the first page of results is ≤ 100 ms. Navigating to a row leaves the transport unchanged during recording. |
| Recording for 30 minutes, a decoder crash, a full cache, a display change and 100 moves from the panel to a window | The audio file remains intact, with zero additional audio buffer dropouts compared with a control run without video. Buffer counts stay bounded and memory use does not grow with each move. |
| Windows, macOS, KDE and GNOME on Wayland, and X11 | Test focus, pinning above another application, rounded corners, return from PiP, scaling at 100/150/200 % and disconnection of the second display. Record separately which requests the compositor rejected. |
