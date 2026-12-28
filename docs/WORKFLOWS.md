# Radour 0.4.1 workflows

**English** · [Русский](WORKFLOWS.ru.md) <!-- languages -->

Start with [your first session](START.md) for audio setup, installation and take recovery. The examples below use the default shortcuts in the GPUI editor on Linux. Run commands from the repository root. For the demos, use JACK or PipeWire with JACK support at 48 kHz. Each demo opens a fresh copy. To continue a session, reopen the latest saved `.ardour` file and keep its entire session folder.

## Find a speaker and correct a line

1. Stop playback. Choose **Сессия → Импортировать субтитры…** (Session → Import subtitles) and select one ASS, SSA or SRT file up to 32 MiB. Check the filename before confirming. **Заменить субтитры** (Replace subtitles) resets existing role rules. **Ctrl+Z** restores both the previous text and its rules.
2. Select an audio track and open **Транспорт → Реплики → Роли и субтитры…** (Transport → Cues → Roles and subtitles). Choose the track or **Весь проект** (Entire project). Enter `^(Ян|Ника)$` in **Имя роли, regex** (Role name) for exactly those two names. Press **Enter** to apply.
3. Press **F10** to see the cue list. If the list is empty, check the spelling. An explicit expression can return zero rows. With the expression cleared, **По имени дорожки** (Match track name) ignores case and falls back to all speakers if the name is absent. Use `^$` to find unnamed lines.
4. Right-click a row and choose **Прослушать точно по границам** (Play exact range) to hear one line. Compare **Прослушать с отступами** (Play with margins) to hear the surrounding dialogue. When two lines start together, **Alt+→** advances to the next row. **Alt+R** repeats the current cue.

To switch between one track and the whole project, toggle **CC** on that track. If the button is hidden, enable **Правка → Параметры → Панели → Реплики на линейке и дорожках** (Edit → Preferences → Panels → Cues on ruler and tracks).

Stop playback and choose **Изменить текст реплики…** (Edit cue text) from the row menu. The whole line starts selected. Use **Shift+Enter** for a line break, **Ctrl+Z** to undo within the draft, **Esc** to discard it or **Enter** to apply. Edit each side of a formatting change separately. The session keeps the correction and the original subtitle file stays untouched. Cues linked to a video montage are read-only.

[Role settings and cue ranges](../doc/lab/lanes/gpui-workspaces.md) · [Text edits and review](../rust-daw/docs/review.md)

## Catch the first consonant without moving the cue

A cue lead moves the playhead. Recording pre-roll captures audio before the visible region. To line up the region with the subtitle, set **До реплики, мс** (Cue lead) to zero. Turn off **Автовоспроизведение** (Auto-play) and click the cue. Leave **Сдвиг, мс** (Offset) unchanged unless you intend to move the role’s timing.

1. Select the input and arm the target track with **●**. Stop the transport and turn off looping and punch. Under **Транспорт → Запись и предпуск** (Transport → Recording and pre-roll), select **Предпуск 2 с** (Two seconds). Near the session start you may hear less.
2. Choose **Воспроизвести с предпуском** (Play with pre-roll) to rehearse. Press **Space** to return. Record with **Shift+<** (Shift and comma on a US keyboard). Press **Space** after the line. Drag the region’s left edge earlier to recover a breath. Stopping before the entry point creates no take.
3. For two speakers, open **F9** and connect each microphone to its own track. Arm both and verify the track count on the transport before **Shift+Space**. One take supports up to eight audio channels in total and one MIDI track. Listen to both tails because input latencies can differ.

**Ctrl+Space during recording discards the entire current take permanently.** To keep the take for comparison, finish with **Space**. After stopping, **Ctrl+Z** removes the take’s regions together and **Ctrl+R** restores them.

[Recording and recovery](../doc/lab/lanes/gpui-live.md) · [Recorder and playlists](../doc/lab/lanes/gpui-workspaces.md)

## Tighten a keyboard part without losing its feel

Run `./run.sh --gpui --music`, select **Keys** and stop playback. **Связано × 8** (Linked × 8) means one source feeds eight repeats. For a variation, make an independent region copy in the main editor first. To start with eight blank bars, use `./run.sh --gpui --music --blank`.

1. Press **F8** or double-click the MIDI region. Drag right on an empty row to draw a note. **Shift+click** adds or removes individual notes from the selection. **Ctrl+A** includes notes off the current page.
2. Open **Инспектор → Квантизация** (Inspector → Quantization). Enable only **Начало** (Start), choose 1/16 and set **Порог** (Threshold) to 20 ticks and **Сила** (Strength) to 50%. Leave **Свинг** (Swing) at zero. Press **Q**. Attacks close to the grid stay put. Others move halfway, preserving note lengths.
3. Adjust the **Velocity** bars by ear. **Ctrl+D** repeats the selection. If any copy overlaps another note of the same pitch and channel, the whole copy operation is cancelled. Shorten the offending note or move the group and try again.

[Music, MIDI import and Octet](../doc/lab/lanes/gpui-music.md)

## Check a picture edit against the dialogue

With FFmpeg on your path, run `./run.sh --gpui --cut`. If the monitor is hidden, press **F7**. Stop playback. Use **▶** under the picture to find the second clip, then **Shift+→** to advance a few frames. Click **Разрез** (Split) to cut at the nearest frame boundary. At a join, the right clip is selected.

Click inside the second half and use the lower **←** to swap it with its neighbour. The playhead stays at the same time. Check both sides of the join. Picture, its own soundtrack and cues move together. Voice takes, music, markers and automation on other tracks stay put. Use **↶** for video undo.

**Every successful picture edit saves the entire working copy, including mixer changes.** Click **Путь копии** (Copy session path), close the window and wait for verification. Keep the external videos. For export, substitute the saved path and choose a new output outside the session folder.

```sh
./run.sh --video-export "/path/Studio.ardour" "$HOME/cut-01.mp4"
```

The MP4 export cuts off the stereo master at the end of the last frame. Check reverb tails and sync, especially with variable frame rates. Switchable subtitles carry text only. ASS styling and karaoke are lost in this export.

[Video editing and export limits](../doc/lab/lanes/gpui-video.md)

## Restore a missing Windows VST

Use a build with bundled Wine. If a missing plug-in prevents a session from opening, use `./run.sh --gpui --workspace` to check the same x86-64 VST2 or VST3 version in Studio. In **Сессия → Плагины и Windows VST…** (Session → Plug-ins and Windows VST), **Другая папка…** (Other folder) expects the Wine prefix containing `system.reg`, `drive_c` and `dosdevices`.

Click **Найти всё** (Find all). A listed file can still fail to load. Close other applications using the prefix and back it up before **Активировать профиль** (Activate profile). Activation runs plug-in code and may update the prefix. Use trusted modules only. Wine can access your Linux files.

Each installation uses one active prefix. Once a Windows plug-in has run, the session and its exports keep using that prefix until you reopen the project. After reopening, select the channel and press **F6** if the channel panel is hidden. Use **В цепи** (In chain) for one embedded editor, **Окно** (Window) to float it or **Параметры** (Parameters) if the plug-in has no editor.

[Windows VST diagnostics](../doc/lab/lanes/gpui-windows-vst.md)

## Inspect a session with Lua or MCP

Save this one-shot query as UTF-8 `status.lua` and run `./run.sh --gpui --music --lua status.lua`.

```lua
return daw.session.status()
```

The first return value becomes JSON. Run trusted scripts on a copy. A Lua error stops execution and leaves earlier changes in place.

For interactive inspection, configure an MCP client for stdio with the absolute path to `run.sh`, arguments `--gpui --workspace --mcp` and environment variable `DAW_MCP_READ_ONLY=1`. The client needs a graphical session. Each launch opens its own window. Choose either Lua or MCP per launch.

Call `session.status` with `{}` after a locally recorded take. Check `last_capture_xruns` for XRUNs during the last completed take and `failed_takes` for recording errors. Listen for dropouts if an XRUN occurred. These counters belong to the window. Even read-only clients can see project text. Keep access restricted to trusted clients.

[Lua and MCP command reference](../rust-daw/docs/control.md)
