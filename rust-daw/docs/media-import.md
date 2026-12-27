# Choosing audio streams and channels in Ctrl+I

**English** · [Русский](media-import.ru.md) <!-- languages -->

## MEDIA-03 · Split a recording by microphone

Select one or more files. The **Channels** (**Каналы**) row shows the channel count or a range if the files differ. The check runs in the background. You can proceed immediately with a standard **Ctrl+I** import. To split the audio from a video, first select its audio stream in the same dialog.

| Mode | Keys | Result |
| --- | --- | --- |
| **As recorded** (**Как в файле**) | **0** | Keeps channels together. The timeline accepts mono or stereo. The source list accepts up to 16 channels per file. |
| **Separate mono files** (**Отдельные моно**) | **C** or **С** on a Russian keyboard | Creates one mono file per channel. Choose new tracks or the source list only. |
| **Channel N only** (**Только канал N**) | **1**–**9**, then **+** or **−** | Takes the same channel number from each selected file. You can also use the channel selector buttons. |

Channels are numbered from 1 in file order. Press **2** to take the second microphone from a three-channel recording. To insert all three microphones together, press **C**, choose **Playhead** (**Головка**) and press **Enter**. This creates three synchronized tracks. **Ctrl+Z** undoes the entire import. When taking one channel per file, you can also place the files end to end on the selected track or use their **BWF timestamps**.

Changing the file selection or the audio stream resets the mode to **As recorded** (**Как в файле**) and displays a hint. If any file lacks the selected channel, choose a different number in the dialog. If you select separate mono files while targeting an existing track, the destination switches to **New tracks** (**Новые дорожки**). With BWF placement, each channel inherits its source file’s position.

### Move a group of BWF files to a chosen position

If the microphones recorded together with synchronized clocks, you can preserve the intervals between recording start times when moving the group.

1. Drag several audio files to the desired position on the timeline. The import dialog opens with the files checked and **Drop point** (**Точка**) selected. If you dropped the files on an audio track, check its name in the destination row. Dropping them on empty space selects **New tracks** (**Новые дорожки**). A single file dropped on the timeline still imports immediately.
2. To select files from a folder instead, press **Ctrl+I** and check the WAV/BWF or RF64 files. The default here is **Session start** (**С начала**). Choose **Playhead** (**Головка**) to use the playhead position from when you opened the dialog. Opening it from the context menu also lets you use the point where you clicked.
3. Press **Shift+B** (**Shift+И**) or choose **BWF from point** (**BWF от точки**). The earliest recording starts at the chosen position. The other recordings move with it. Use ← and → to change the anchor. Press **Shift+B** again to turn off timestamp placement.
4. Check the file count and the earliest and latest start positions in session samples. If all recordings start together, the dialog shows one position. **Enter** confirms the whole group. **Esc** closes the dialog before confirmation. **Ctrl+Z** undoes the entire group after import.

Press **B** (**И**) to restore the original positions. This mode measures each timestamp from sample zero on the timeline. Choosing **Session start** (**С начала**) or **Playhead** (**Головка**) turns off absolute placement. **Sources only** (**Только источники**) does not place anything on the timeline. Takes on the same track can overlap. If you split a recording by microphone, every channel retains its source file’s start time.

For example, suppose the first file has a sample rate of 48 kHz and a timestamp of 790,000, and the second has a sample rate of 44.1 kHz and a timestamp of 110,250. In a 48 kHz session, the positions in selection order are as follows.

| Mode | First file | Second file |
| --- | ---: | ---: |
| **B** | 790,000 | 120,000 |
| **Shift+B** from sample 24,000 | 694,000 | 24,000 |

### Check take positions before importing

- With **Shift+B**, the importer calculates each offset from the earliest timestamp using the original sample rates. It then rounds each offset once to the nearest session sample. Half samples round up. File order stays the same. The `TimeReference` in each derived WAV retains the original recording time expressed at that WAV’s sample rate.
- Each region must start between the session start and 24 hours after the session end, inclusive. Zero is a valid timestamp. If the original recording time falls too far outside the session, try **Shift+B**. For missing, ambiguous or damaged timestamps, correct the metadata or turn off BWF placement. The importer does not infer recording dates or detect midnight crossings.
- Each file can be up to four hours long and must yield at least one sample after resampling. The last occupied sample must be below 2⁴⁸. In **Ardour** mode, the check rounds fractional lengths up. For explicit Rust resampling, it uses the exact rounded length of the resulting WAV.
- The BWF preview warns you before copying if the batch would exceed 2 GiB. This limit includes all temporary copies and derived WAV files, including headers. Try selecting one channel, choosing fewer files or pressing **Q** to switch back to **Ardour**. The check does not reserve disk space.
- If a timestamp is invalid, the dialog stays open. Check the named file or deselect it. Creating derived WAV files requires readable source metadata even for a standard import.
- Before submitting the batch to the engine, the importer rechecks the source selection and the positions in the temporary copies. It then verifies the sample rate, length, channel count and timestamp of every output. Any mismatch cancels the entire import. If a file changed, select it again. The command interface supports [absolute BWF placement](control.md#placing-takes-by-bwf-timestamp).

### Channel selection limits

- Supported formats include [PCM](../../doc/lab/lanes/media-formats-03.md) in WAV/BWF, RF64, Wave64, AIFF/AIFC and CAF. Unix also supports 16-bit and 24-bit [FLAC](../../doc/lab/lanes/media-flac-03.md) with a known length and 1–8 channels. On Linux, you can split an audio stream extracted from a video. For other supported formats, press **0** for **As recorded** (**Как в файле**) and use **Q** to select **Ardour** for sample rate conversion.
- Choose a channel from 1 to 64 that exists in every file. One import can produce up to 16 files. When splitting channels, temporary source copies and derived WAV files together must fit within 2 GiB. The engine limits each file to four hours.
- [Channel processing](../crates/desktop/src/ardour/live/import_audio/channels.rs) creates mono Float32 WAV files such as `00-poly-ch01.wav` and `00-poly-ch02.wav` without summing or normalization. If names collide, give the source files distinct names. When **Q** selects resampling, the audio and BWF timestamp are converted to the session rate once. Other source metadata is omitted from derived WAV files.
- On Linux, the [preview](../crates/desktop/src/ardour/live/import_audio/channels/preview.rs) keeps the source file descriptors open until copying finishes. It checks file order, size, device, inode, modification time and metadata change time. Replacing a file after preview cancels the import. The engine receives all prepared channels in one command. This mode imports copies into the session without linking to external files.

### If a file changes between selection and import

Deselect the file, check the source and select the correct version again. On Linux, the dialog keeps PCM and FLAC sources open after a successful preview, including for standard imports and **Q** mode. For [MIDI](../crates/desktop/src/ardour/live/view/import_dialog/midi.rs), it keeps files open if you have viewed their summaries and left them checked. Returning to a row reuses its summary. An in-place edit or replacement with a copy of the same name before copying finishes cancels the entire import.

When you drop multiple PCM or FLAC recordings on the timeline, the dialog waits for header checks. Standard import through **Ctrl+I** is available immediately. For files without a completed preview, validation starts during batch preparation. [Before copying](../crates/desktop/src/ardour/live/import_audio/staging.rs), the importer checks all source names and their combined size. During copying, it verifies the originals and copies, including the final file lengths. These checks do not prevent other applications from writing to the files. To cancel, close the dialog before confirming. Once the engine receives the job, wait for the result.

A batch can contain only nonempty regular files. The 128-byte UTF-8 limit applies to each filename including its extension, and to derived filenames. If there is no room to append the channel number, shorten the name before importing. During standard decoding of M4A, AAC and Opus, an FFmpeg error stops the entire batch. The importer checks for a nonempty Float32 WAV before insertion. Corruption that the decoder does not flag may go undetected.

### If disk space or file descriptors run out

The importer writes all derived WAV files to a separate temporary directory. Before sending them to the engine, it finishes writing every channel, syncs the data to disk and rechecks file headers and lengths on the same descriptors. If a write is incomplete, the file system fails or decoding fails partway through a FLAC file, none of these channels reach the playlist. Resolve the issue and retry the import.

The importer removes the temporary directory after success or a handled error. On Unix, it reserves two file descriptors for cleanup. If removal still fails, the message identifies the directory. Check the import result before retrying. Cleanup failure after a successful import leaves the edit in place. Temporary files may remain if the process crashes or loses access to the file system.

## MEDIA-02 · Choose an audio stream from a video in Ctrl+I

In the GPUI editor on Linux, you can import one audio stream from an **MKV, MP4, MOV, MKA or WebM** file. Video and subtitles stay out of the session.

1. Move the playhead to the insertion point. To use an existing track, select the audio track in the session.
2. Press **Ctrl+I**. Choose one file via **Browse files…** (**Обзор файлов…**) or check a file in the list from the `Import` folder next to the session. Click a file or use ↑ and ↓ followed by **Space**.
3. Wait for the **Audio 1/2 · A** (**Звук 1/2 · A**) button. The numbers show the selected audio stream’s position in the list and the total number of audio streams. Beside it you’ll see the absolute stream index within the container, codec, channel count, sample rate, language and title. If video occupies stream #0, the first audio stream may be #1.
4. Click **Audio** (**Звук**) or press **A** (**Ф**) to select the next stream. **Shift+A** goes back one. The list wraps in both directions. The stream marked as default is selected initially. If none is marked, the first audio stream is selected.
5. **Tab** cycles between new tracks, the selected audio track and the source list only. For timeline placement, choose **Playhead** (**Головка**) or **Session start** (**С начала**). Press ← or → to switch positions. Opening the dialog from the context menu lets you use the point where you clicked.
6. Press **Enter** or click **Import** (**Импортировать**). Press **Esc** to exit before confirmation. After a successful import, **Ctrl+Z** undoes it.

### Placement and format

**Ctrl+I** defaults to **Session start** (**С начала**). Choose **Playhead** (**Головка**) to use the playhead position from when you opened the dialog. The stream’s timestamp within the movie does not shift the insertion point. For example, suppose the second audio stream starts 250 ms after the video. In a 48 kHz session with the playhead at sample 120,000, the first decoded frame lands at sample 120,000. The importer does not add 12,000 frames of silence.

[Extraction](../crates/audio/src/wave/streams.rs) creates a verified Float32 WAV in the session’s temporary directory, preserving the original sample rate and channel count without normalization, panning or a BWF timestamp. If needed, libardour resamples the audio to the session rate. A stream start time cannot substitute for a BWF TimeReference. **Q** and **B** remain available in [standard import mode](control.md#importing-audio-and-midi-into-the-working-session).

### If you can’t import

- Select exactly one container to choose an audio stream. Deselect any other files. While the probe is running or after a read error, pressing **Enter** leaves the dialog open.
- If the codec is unsupported, select another stream. An error never triggers an automatic fallback to the first stream.
- If the file changed, reopen it. On confirmation, the [worker](../crates/desktop/src/ardour/live/import_audio/streams.rs) checks the path, device, inode, size, modification time and metadata change time. It keeps a descriptor for the original file open while you choose. During extraction it reads the stream list again, then checks the extracted stream’s index and properties against your selection. Other programs can still write to the source file.
- Use a regular local file up to 16 GiB. Paths containing symbolic links, playlists, external tracks and network sources are unsupported. MP4 and MOV files must start with the `ftyp` signature. The extracted WAV is limited to 2 GiB. Allow disk space for the decoded samples, the temporary WAV and the session copy.
- You need Linux with `openat2` and `/proc/self/fd`, plus `/usr/bin/ffmpeg` and `/usr/bin/ffprobe` with the `fd` input protocol and a decoder for the selected stream. Both programs were tested at version **9.0.2**. Check the Input section of `ffmpeg -hide_banner -protocols` and `ffprobe -hide_banner -protocols`. If `fd` is unavailable, the importer will not fall back to opening the source by path. See the [requirements and measurements](../../doc/lab/lanes/media-streams-03.md).

### Extract audio from the terminal

First list the available audio streams and check the `index` field. If the take you want has index 2, the second command saves it to a new file.

```bash
./run.sh --gpui --audio-streams "episode.mkv"
./run.sh --gpui --extract-stream "episode.mkv" 2 --out dialogue.wav
```

The index covers the entire container, including video and subtitle streams. Check it again for each file. These commands leave the source container and session unchanged and never overwrite an existing destination file.

## Status and verification

The [dialog](../crates/desktop/src/ardour/live/view/import_dialog/audio.rs) requests information in the background. The [job queue](../crates/desktop/src/ardour/live/view/import_dialog/jobs.rs) runs at most one check of each kind at a time for video containers, audio file headers and MIDI summaries. If you switch quickly, only the most recent pending selection is kept. Closing the dialog cancels the pending task. An ffprobe request already in progress may run until it finishes or reaches the 30-second timeout. The dialog discards replies after you replace the selection or close the window. Audio stream selection is local to **Ctrl+I**. It does not apply to files dropped on a track or to MCP/Lua commands.

In `import_dialog`, `channel_mode` can be `native`, `split` or `mono`. For a single channel, `channel` contains its one-based number. Otherwise it is `null`. If the selection is invalid, `channel_error` gives the reason. For PCM and FLAC, `channel_probe.state` goes from `loading` to `ready` or `error`. In `ready`, `min`, `max` and `total` give the minimum, maximum and combined channel counts. For video, see `stream.channels`.

The [BWF preview](../crates/desktop/src/ardour/live/view/import_dialog/bwf.rs) populates `import_dialog.bwf_preview` only when timestamp placement is active. Otherwise the field is `null`. A value of `state=loading` means the check is still running. With `state=error`, the `error` field gives the reason. In `ready`, `count` and `positions` describe the source files in list order before splitting channels. The `first` and `last` fields give the minimum and maximum start positions. For the absolute placement example above, `positions=[790000,120000]`, `first=120000` and `last=790000`.

[Placement tests](../crates/desktop/src/ardour/live/view/import_dialog/audio/tests/bwf.rs) cover zero and 64-bit timestamps, half-sample rounding, retaining the selection after an error, duplicate `bext` chunks, position limits and changes to the selection during a check.

[Channel tests](../crates/desktop/src/ardour/live/import_audio/channels/tests.rs) cover zero and 64-bit BWF TimeReference values, Float32 precision, 44.1 → 48 kHz conversion, 16-bit and 24-bit FLAC, validation of the whole batch before WAV creation, name collisions and file replacement during copying. The tests use the local `flac` program to generate FLAC files.

[Staging tests](../crates/desktop/src/ardour/live/import_audio/staging/tests.rs) cover an empty or missing file at the end of a batch, name conflicts, the 2 GiB limit using a sparse file, a long path, a filename at the 128-byte limit, file replacement with unchanged size and modification time, and cancellation before submitting channels that have already been split. [Queue tests](../crates/desktop/src/ardour/live/view/import_dialog/audio/tests/jobs.rs) simulate 4,096 selection changes, cancellation of the system file picker and repeated navigation through 16 checked MIDI files.

The [compressed audio test](../crates/desktop/src/ardour/live/import_audio.rs) corrupts one AAC packet in a synthetic M4A file. In a local comparison, FFmpeg 9.0.2 with default settings returned exit code 0 and 10,001 frames instead of 11,025. With `-xerror` it returned exit code 183. The test checks that the batch fails regardless of the exact nonzero exit code.

[Failure tests](../crates/desktop/src/ardour/live/import_audio/channels/tests/failures.rs) simulate a short write and a disk-full error on the last of 16 channels, retrying after an error, and corruption in the middle of a three-channel FLAC file. On Linux with `/usr/bin/prlimit`, the tests also check file descriptor exhaustion. The 64-descriptor limit applies only to a separate child process in the test.

For standard imports, `import_dialog.stream` is `null`. When you select a container, the `state` field takes one of the following values.

| Value | What the dialog shows |
| --- | --- |
| `loading` | Checking audio streams |
| `multiple` | The container is selected along with other files |
| `error` | The check failed. See `error` for the reason. |
| `ready` | The selected stream has absolute index `index`. There are `count` audio streams. Confirmation is disabled when `supported=false`. |

In `ready`, the dialog provides `language`, `title`, `codec`, `rate`, `channels` and `start_frames`. The start position is measured in frames at the original audio sample rate. Missing language, title and start time values can be `null`. The insertion point stays in `import_dialog.at` in session samples.

[Stream selection tests](../crates/desktop/src/ardour/live/view/import_dialog/audio/tests.rs) use a synthetic `00-streams.mkv` with video stream #0 and two mono FLAC streams of 48,000 frames each at 48 kHz. Stream #1, “Голос”, has language `rus` and a 441 Hz tone. Stream #2, “Voice”, has language `eng` and a 672 Hz tone and starts 250 ms later. The tests check the exact length of `00-streams-a2.wav`, selection of the correct tone, rejection after replacing the source with an identical copy, in-place changes and selecting again after an error.

The external MKV check runs when both programs list `fd` on its own line in the `Input` section. Machines without this capability still run the dialog state, file list and error handling tests. Pass `--nocapture` to see the message when the external check is skipped.

Run the tests from the repository root.

```sh
rust-daw/dev.sh test --locked -p daw-lab -- --nocapture import_audio:: import_dialog::
```
