# Video editing in a live GPUI session · V1

**English** · [Русский](gpui-video.ru.md) <!-- languages -->

## Quick start

You need Linux x86-64, JACK or PipeWire with JACK support at 48 kHz, FFmpeg on your PATH and the bundled `daw-lab`, `daw-video` and `dawlab-engine` executables from the same build.

```sh
# Run from the root of the Radour repository
./run.sh --gpui --cut
```

This opens a **copy of Studio**. The first clip has six dialogue cues. A short grid clip with three captions follows. The session already contains the audio for the first clip. The second clip has its own soundtrack on the **FilmCraft** stereo track. Its fader, Mute control and routing to the master work just as they do on other tracks.

![Studio tutorial project with two video clips](../../../rust-daw/docs/screens/v1-cut.png)

Click ▶ below the monitor to jump to the start of the second clip. Step forward a few frames and click **Разрез** (Split). Place the playhead in the second half, click **←** in the bottom row and check the boundaries of the corresponding regions on the audio track. Click **↶** to restore the original order.

**Check sync after a picture edit.** The picture, its own soundtrack and its cues move together. Recorded takes, music, MIDI, markers and automation on other tracks keep their positions in the session. If you have already recorded the dialogue, check that it still lines up with the picture after each edit. Export also trims the master at the end of the film.

## Using your own footage

Close the original session first. For a single clip, use `--video` and `--montage`. Each `--append-video` option adds another clip when you create the sequence. You can supply `--append-subs` for that clip. For the first file, `--subs` takes precedence over the embedded DAW Lab cue list. All source clips stay at their original paths.

```sh
./run.sh --gpui --ardour "/путь/Серия/Серия.ardour" --live --montage \
  --video "/путь/Сцена 1.mp4" --subs "/путь/Сцена 1.ass" \
  --append-video "/путь/Сцена 2.mkv" --append-subs "/путь/Сцена 2.srt" \
  --lead-ms 1500
```

In a regular session without a montage, `--video` opens the video for reference only. This is useful if you have already imported the audio. When you first create a montage, decoding the soundtrack to PCM takes time and disk space before the working copy opens. Subsequent cuts reuse the same sources.

| Task | Controls |
|---|---|
| Open the editor, show the monitor or detach the video window | F3, F7, F11, respectively |
| Position the playhead | Click the video ruler. The clip under the red playhead is highlighted in gold |
| Step one frame backward or forward | Shift + ← or →, or the −1 and +1 buttons. Press Space to stop the transport before editing |
| Jump to the start of the current or previous clip, or to the next clip | Use ◀ and ▶ in the upper row below the picture |
| Split at the nearest video frame boundary | Alt + Shift + S or **Разрез** (Split) |
| Trim the part of the clip before or after the playhead | Alt + Shift + I or O, **Срез слева** (Trim left) or **Срез справа** (Trim right). Later clips shift to close the gap |
| Swap a clip with its neighbor | Alt + Shift + ← or →, or the ← and → buttons in the lower row |
| Remove a clip | Alt + Shift + Delete or **Убрать** (Remove). At least one clip must remain |
| Undo or redo a video edit | Alt + Shift + Z or Y, or the ↶ and ↷ buttons. Video has a separate history of up to 64 edits per run |
| Select a speaker and navigate between cues | Press F10, use the scope button, then press Alt + ← or →. You can adjust the lead time. «Автовоспр.» (Auto-play) controls whether playback starts after a jump |

After a swap, the playhead stays at the same time. At a cut, the clip on the right is selected. If your system uses Alt + Shift to switch keyboard layouts, you can use the mouse for the same commands. The filter `--speaker '^Анна$'` shows only cues for the specified speaker. Filtering the view leaves all cues in the film.

## Scrolling the video ruler

Thumbnails are [anchored to session time](../../../rust-daw/crates/desktop/src/video/strip.rs). Hold Shift and scroll the mouse wheel to move the loaded frames along with the tracks. In a live session, a separate decoder prepares nearby frames on both sides of the visible area. The cache holds up to 96 thumbnails. While the exact thumbnail loads, the ruler may show a nearby frame from the same clip within one thumbnail cell of the requested position. After a long jump into an uncached part of the film, the first frames may take a moment to appear. Neither the monitor nor the exporter uses this substitution.

The regression test uses the Studio color bars in Xvfb at 1× scale. It simulates Shift and mouse wheel input in both directions at two speeds, verifies that the ruler moves and samples a row of screen pixels during scrolling. Colored pixels must cover at least 95% of the sampled row. A separate check verifies that the image changes.

```sh
app="$PWD/local/GPUI"
python3 -B tools/lab/engine/test_live_ui.py --tree "$PWD" --fixture "$app/examples" \
  --client "$app/bin/daw-lab" --host "$app/host/dawlab-engine" \
  --launcher --workspace --filmstrip --report "$(mktemp -d)/report"
```

## Reopening and exporting a session

**Every successful video edit saves the entire working copy**, including current mixer changes. Click **Путь копии** (Copy session path) at the bottom right. The terminal prints the same `.ardour` path after «Рабочая копия» (Working copy). Close the window and wait for the verification message. Replace the example path below with that path.

```sh
project="$HOME/projects/DAWLab/local/GPUI/exports/dawlab-XXXXXX/Studio/Studio.ardour"
./run.sh --video-export "$project" "$HOME/Серия-V1.mp4"
./run.sh --gpui --ardour "$project" --live
```

Reopening the session creates another working copy. Keep the entire session folder, including `interchange` and `DAWLab-Video-*.fcproj`. You also need the external video files. Once the copy is linked, you can reopen it without passing the source clips and subtitles again. Running `--cut` again always creates a fresh demo.

Run the export from the terminal with the working copy closed. Choose a new filename outside the session folder. The MP4 contains H.264 video, the Ardour stereo master encoded as AAC and, if there are cues, a switchable mov_text subtitle track. The export does not add the source container’s soundtrack a second time over the master. The audio project retains the original PCM and mixer settings. For an uncompressed master of the entire session, use `./run.sh --music-wav "$project" "$HOME/Серия.wav"`.

## Implementation and verification

[Linked editing](../../../rust-daw/crates/film/src/conform.rs) uses the [FilmCraft sequence model](https://github.com/storytold/filmcraft/blob/290cbd5a9b9369947cff1d260be6a20613bfca13/crates/project/src/sequence.rs#L142-L177) and [caption tracks](https://github.com/storytold/filmcraft/blob/290cbd5a9b9369947cff1d260be6a20613bfca13/crates/project/src/caption.rs#L119-L175) from the pinned revision. The editor converts interval boundaries from integer ticks to absolute sample positions. Adjacent regions share a boundary. Overlapping cues go on separate tracks.

The [client](../../../rust-daw/crates/desktop/src/ardour/live/film.rs) prepares a new version of the sequence, opens it for verification and sends a bounded edit map to the [libardour host](../../../tools/lab/engine/film.inc). The host checks the transport state and the region IDs on the managed track. It stores the document key, SHA-256 digest and links to audio sources in Extra/DAWLabFilm. The new FilmCraft history is committed only after the snapshot is saved. Older document versions remain alongside it for earlier snapshots. Do not edit the managed track manually in an external editor.

The [GPUI test](../../../tools/lab/engine/test_live_ui.py) runs the actual client in an isolated virtual environment. The [export test](../../../tools/lab/engine/video_test.py) uses two generated clips, four colors and four audio frequencies. The environment must provide Xvfb, bwrap, virtual PipeWire and JACK, software Vulkan, ImageMagick, Python and FFmpeg. With system Vulkan available, run the following command from the root of the installed build.

```sh
app="$PWD/local/GPUI"
python3 -B tools/lab/engine/test_live_ui.py --tree "$PWD" --fixture "$app/examples" \
  --client "$app/bin/daw-lab" --host "$app/host/dawlab-engine" \
  --launcher --workspace --montage --dpi 2 --dual --report "$(mktemp -d)/report"
```

If you use a separate Mesa build, pass `--lavapipe` followed by the directory containing its `usr/lib` and `usr/share/vulkan/icd.d/lvp_icd.json`. In the V1 test on Linux, all 80 frames matched the expected result. The test compared sample windows from the preview and the decoded master at frames 0, 24, 25, 39, 40, 64, 65 and 79, covering the start, both sides of all three cuts and the end. All four cues survived reopening and export.

![Verification of four clips and their combined audio](../../../rust-daw/docs/screens/v1-montage.png)

### V1 limitations

- One sequential video track supports up to 32 sources at creation and 4096 clips. The first clip sets the frame grid. FilmCraft must support the source format. Further testing is needed to verify accuracy with arbitrary variable-frame-rate (VFR) footage, nonzero starting presentation timestamps (PTS) and mixed frame rates in one sequence.
- The session must start at zero. The soundtrack requires a stereo master. The first audio stream is converted to stereo at the session sample rate. Existing multichannel tracks in the session are left unchanged.
- ASS and SRT provide cues with timing, text and speaker roles. MP4 export omits ASS styles, karaoke and positioning. FilmCraft retains speaker roles. The GPUI client reads the montage link. The older GTK window may still show the original cue layout.
- The mixer, view and video each have a separate undo history. Stop the transport before editing video. The session end may extend beyond the end of the film to avoid cutting off other tracks.
- Software tests do not cover hardware playback, physical input devices, other platforms, long projects under load, full transitions or multilayer compositing.
