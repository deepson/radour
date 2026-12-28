# Your first session in Radour 0.5.0

**English** · [Русский](START.ru.md) <!-- languages -->

[Build instructions](../doc/lab/build-linux.md) · [Editor](../doc/lab/lanes/gpui-workspaces.md) · [Recording recovery](../doc/lab/lanes/gpui-live.md) · [Signal flow, sends and detectors](ROUTING.md)

## Check the installation without an audio interface

For an [installed package](INSTALL.md) run `radour --version`. Use `radour` in place of `./run.sh` in the examples below. For a source build, run the additional smoke test from the Git root.

```bash
./run.sh --version
tools/release/build-linux.sh --output "${RADOUR_GPUI:-$PWD/local/GPUI}" --smoke
```

You should see `Radour 0.5.0` and a PASS report. The smoke test opens a copy of Base with a test backend and checks the templates, WAV files and video process. It does not record from a physical microphone.

## Record a test take

1. Start JACK or PipeWire with JACK support at 48 kHz. Run `./run.sh --cinema`. Connect headphones before recording.
2. Use the routing controls in the top bar to select the master output and recording source. Check the levels. When you open a copy, you may need to reassign external ports.
3. Press **Space** to listen. Use **Alt+←** and **Alt+→** to move between cues. Check how much lead-in you hear before each line. **Автовоспр.** (Auto-play) controls whether playback starts after a jump. **Автовход** (Auto-input) controls input monitoring.
4. Select a mono track, arm it with **●** and press **Shift+Space** or click the Record button on the transport. Press **Space** to end the take. Check the beginning and end before recording the next one. Before an important recording, test the entire workflow on your system.
5. Drag the edge of a region, adjust a fade and compare the waveform before and after **Ctrl+Z**. Below the tracks, switch between **Цепочка** (Chain) and **Микшер** (Mixer). Right-click the gear icon to open the appearance settings.
6. Press **Ctrl+S** and copy the path from the session menu. Close the window, wait for the check to finish and open the latest copy. Verify that the region, fades and inserts are still there.

### Jump to a cue while a take is saving

Press **Space**, then immediately press **Alt+→**. While the previous take is saving, Radour queues one jump. You can change direction with **Alt+←**, return to the current cue with **Alt+R** or cancel the pending jump with **Esc**. Once the save succeeds, Radour carries out your last choice. The lead-in and **Автовоспр.** (Auto-play) settings apply as usual. To start the next take, press Record again.

An XRUN during recording or a failed save cancels the jump. Check the warning and the end of the take before you continue.

## Open your own session

Use trusted, self-contained Ardour 9.8 sessions in format 7003 with a stereo master and no separate monitor bus. Close the original session in other editors, turn off punch recording and disarm the tracks. Check that the sample rate matches the server. Replace the paths in this example.

```bash
./run.sh --ardour "/path/Project.ardour" --live \
  --video "/path/episode.mkv" --subs "/path/episode.ass" \
  --speaker '^(Анна|Маша)$' --lead-ms 350
```

The **CC** button on the track controls filtering and highlighting. ASS files can include character names. SRT files often omit them, in which case you can leave out the filter. Keep the original media separate. If something goes wrong, keep the entire working copy folder, including hidden recovery files.

## Troubleshooting

| Symptom | What to check |
| --- | --- |
| Radour asks for GPUI after you clone the repository | Run the full Linux build. The Cargo target directory alone does not include the host. |
| The window opens but there is no sound | Check JACK, the sample rate and the master outputs. With PipeWire, try `pw-jack ./run.sh --cinema` if needed. |
| Your previous effects are missing | The base installation includes the built-in effects. Git does not transfer your existing plugin collections or Wine prefixes. |
| A session will not open | Try Base, then check the session format, plugins and media files. Save the error message for diagnostics and remove any personal paths. |
| The installation directory already exists | Keep `exports` intact. Build in a fresh clone or specify a new directory with `--output` and run its `start.sh`. |

When reporting a problem, include the version, Linux distribution, graphical session type, audio backend, sample rate, buffer size and brief steps to reproduce it in Studio. Leave out private recordings, licenses and keys.

## What to do after an XRUN

Read the status bar after you stop recording. If the region header shows `XRUN`, right-click it and choose **Положение** (Position) → **К следующему XRUN** (Go to next XRUN). Choose it again to jump to the next marker. After the last marker, navigation wraps back to the first. A dropout warning means some input data may be missing from the file. Save the take, listen around both ends of the affected section and record the line again if necessary. Check CPU headroom and the JACK or PipeWire block size. Even a WAV file of the expected length can contain gaps in the audio.

## Use Windows VST plugins in a build with Wine

1. Open **Поиск плагинов и установка Windows VST** (Find plugins and install Windows VSTs). For a new prefix, choose **Radour**. To use plugins already installed, make a copy of the prefix and select that copy with **Другая папка…** (Other folder…). The **~/.wine** button selects the default location.
2. If you still need to install a plugin, click **Выбрать EXE…** (Choose EXE…), check the path and click **Запустить этот EXE** (Run this EXE). Skip this step for existing plugins.
3. Click **Найти всё** (Find all). For plugins you have verified, click **Активировать профиль** (Activate profile). Activation runs plugin code and may modify the prefix. A Wine prefix does not restrict access to your Linux files.
4. Select a channel, add an effect from the Windows list and double-click the insert. To use multiple editors in a chain, use the embedded Windows display. If you change the display type, reopen the session. Use the keyboard switch in the editor to check which application receives the **Space** key.
5. Save the working copy, reopen it with the same profile and check the parameters. If a plugin fails, save the recording and check the result after reopening the session. Before exporting, make sure all required inserts respond.

## If part of a take could not be written to disk

After a recording error, check the free disk space and permissions on the working copy folder. Close the session and copy the entire directory, including hidden files. Tracks recorded successfully during the same pass may already be in the playlist. Radour leaves a stereo region out of the playlist if one channel is missing.

Open `failed-take-*/capture.json` in the session folder. The `paths` field lists the source channel paths relative to the session, in input order. For a group recording, look for `paths` in each entry in `captures`. Check the duration and contents of each WAV file. The `start` field gives the original position in samples, and `residual` specifies an additional latency correction. Compare these values with the timeline before importing the files again. An empty file contains no signal.

If Radour could not save the snapshot or move the journal, keep `.dawlab-recording.json`, `*.pending`, `*.reclog` and the files in `interchange`. You can recover only data that reached the disk.

### Extract channels from a backup copy

In GPUI, open another session, such as the Studio tutorial, and press **Ctrl+O**. Drag a single journal file from the closed working copy into the window or select it through **Обзор файлов** (Browse files). Use **Куда…** (Destination…) to choose an output folder. By default, Radour saves the results in the working copies folder. Click **Извлечь каналы** (Extract channels) or press **Enter**. When extraction finishes, check the number of channels saved and click **Показать отчёт** (Show report). Radour keeps the current session open without switching to a new one.

To recover from the terminal, close the application and specify one journal in the backup copy. Choose an existing output folder outside the session directory on a disk with enough free space. The paths below are examples.

```bash
./run.sh --recover-take "/mnt/backup/Studio/failed-take-abcdef/capture.json" --out "/mnt/rescue"
```

After a crash, you can specify `.dawlab-recording.json` in place of `failed-take-abcdef/capture.json`. The command runs without a window or an audio server. It creates a new `recovered-…` directory in the output folder with a `report.json` report. In the report, `lane` and `channel` start at 1, `track` identifies the track and `output` gives the relative filename. If a channel fails, its entry includes an `error` field. If some channels are unavailable, the command returns a nonzero exit code and leaves the successfully recovered files in the output folder.

Recovery writes each audio channel to a separate mono Float32 BWF file. The start time comes from `start`. The initial `residual` correction has already been trimmed from the audio. Compare the sample counts (`frames`) across channels and listen to the start and end of each file. You can use one intact channel of a stereo pair as mono. Loop recording may have written several passes in succession. Check the boundaries of each pass separately. Radour saves MIDI only if it can read the file containing the musical events. The journal and session stay in place. Each run creates a new folder. If an active journal prevents a session from opening, this command does not automatically lift that restriction.
