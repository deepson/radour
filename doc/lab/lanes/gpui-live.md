# Recording in GPUI with JACK and libardour

**English** · [Русский](gpui-live.ru.md) <!-- languages -->

This guide is for Linux with JACK or a JACK-compatible PipeWire server running. Start with the built-in 48 kHz example. Make sure the output is set to your headphones.

```sh
# From the root of the Radour repository
./run.sh --gpui --example --live
```

1. **Input (Вход)** cycles through mono ports. **Output (Выход)** cycles through stereo pairs on a single JACK client. Right-click either button to choose directly from a list. Click **↻** after connecting a device. The full names of the selected ports appear at the bottom. Stop the transport before changing the output and check it before playback.
2. Use **G / R / D / A** to [trim regions, adjust fades and edit levels on the waveform](gpui-workspaces.md#регионы-и-автоматизация). Audio edits share an undo history with the mixer. Press **Space (Пробел)** to start or stop playback. Click the ruler or waveform to move the playhead. **Home** returns to zero. **←** and **→** jump between region starts. Use **+**, **−** and **0** to zoom.
3. Use **Alt+→**, **Alt+←** and **Alt+R** for rehearsals. In the example, the first cue starts at 175 ms after the offset is applied. With 100 ms of pre-roll, the playhead lands at 75 ms, or sample 3,600.
4. Click **●** in the track header or mixer to select a mono track, or leave the selection empty to create a new one. Click **Record (● Запись)**. The host connects the selected input to the track for this take. Connections on other channels made through the [channel strip menu](gpui-workspaces.md#дорожки-соединения-и-эффекты) are independent of this button. If Auto-play («Автовоспр.») started playback when you jumped to a cue, recording starts again from the cue’s pre-roll position. During ordinary playback, stop the transport first. The meter switches from the master to the input. The track monitors disk playback to keep Radour from routing the microphone back to the output.
5. Press **Space** to finish. The take stays on the [selected track](gpui-workspaces.md#запись-дублей) or appears on a separate mono track. The playhead returns to its starting position. Make sure the XRUN count for the take is zero. Check for warnings at the bottom of the window. If recording started at a different position than requested, the program shows the actual start.
6. Click **M** on the previous take to mute it for the next playback. The **−** and **+** buttons on the track adjust the fader in 1 dB steps. **Ctrl+Z** and **Ctrl+Shift+Z** undo and redo changes to the fader, mute and Auto-play («Автовоспр.») in this window. These history commands never delete recorded files. **Ctrl+S** saves changes to the working copy.
7. Click **Working copy path (Путь копии)** and close the window. On close, the program saves your edits and reopens the copy in a separate libardour process for verification. If verification fails, read the message and check the copy before continuing. In the main editor, use **Session → Open (Сессия → Открыть)** to open the copied path.

## Your own session and subtitles

Save and close the session in any other editors, disarm the tracks and disable punch recording. The server and project sample rates must match. To resume work, select the most recently saved copy. Each launch copies the entire directory once. Subsequent takes in the same window use that copy. Check free disk space in advance. By default, the result goes in `local/GPUI/exports/dawlab-*/`. Use `--out` to specify another existing directory outside the source session.

```sh
./run.sh --gpui --ardour "/путь/к/сессии.ardour" --live \
  --subs "/путь/к/серии.ass" --speaker '^(Анна|Маша)$' --lead-ms 350
```

* Without `--subs`, the program reads the embedded version 1 copy of `DAWLabSubtitles` from Extra. It does not open an external file by its saved name. Explicitly selecting an ASS, SSA or SRT file replaces the text for this window. Use `--speaker` to specify a regular expression for the role field. Omit this option for SRT files without roles.
* Click **CC** in a track header to link cue navigation and highlighting to that track. An explicit filter takes precedence. By default, an exact, case-insensitive match between a role and the track name selects that role. If there is no match, the project-wide cue selection applies. Click **Entire project (Весь проект)** to restore that selection. Click a cue to jump to its start with pre-roll.
* **Hide (Скрыть)** controls highlighting. Adjust the pre-roll in 100 ms steps in the interface or in 1 ms increments up to 30 seconds on the command line. Jumps stay within the session boundaries and never go below zero. Auto-play («Автовоспр.») is saved as a native session property. Auto-input («Автовход») still controls monitoring. Changes to the filter, text source, visibility and pre-roll are temporary in this mode. To save the cue data, use the `--box` editor.

## Supported sessions and recovery

The host is designed for trusted, self-contained Ardour 9.8 sessions in format 7003 with a stereo master and no separate monitor bus. The original stays untouched. Opening the working copy clears external hardware connections and keeps internal connections in the graph. When you resume work in the regular editor, check the outputs and hardware routing. The output selection applies to the current connection.

The host supports native processors, seven LV2 effect IDs from the ACE suite (EQ, Delay, Reverb and the mono and stereo versions of Compressor and Expander), ACE Reasonable Synth and Octet. The installed bundle adds 44 LSP, 8 Calf and 4 EQ10Q plugins. The host refuses to open a session containing an unsupported processor. For RX and other effects outside the catalog, use `./run.sh --box`. For a separate timestamped recording, use [`--overdub --bwf`](gpui-timeline.md). The three-minute recording limit applies to CPAL. In `--live` mode, libardour records directly to disk. The waveform overview is generated from WAV files outside the audio thread. It may be unavailable for other file types.

* If the input connection drops, the program tries to finish and save the take and warns you to check the end.
* If JACK stops, the program tries to save the readable portion of the input WAV to `recovered-*/Take-<позиция>.wav`. The file includes a BWF timestamp. A `capture.json` file is saved alongside it. The interrupted take stays out of the playlist until you insert it manually. The original WAV stays in place. After restarting the server, click **Connect JACK (Подключить JACK)**, check the ports and resume from the last save. Recording will not start automatically.
* If the process crashes, the file system reports an error or a save is unconfirmed, preserve the entire directory, including `.dawlab-recording.json`, `.pending` and `.reclog` if present. Signs of an unfinished recording block automatic opening. Data that has yet to reach the disk may be lost.

## Measuring residual latency

[loopback.py](../../../tools/lab/engine/loopback.py) works with files and never opens audio devices. It requires Python, NumPy and SciPy. The `prepare` command creates a fresh example with a two-second, nonperiodic stereo signal at 48 kHz that peaks at about −36 dBFS. The standard example stays unchanged.

```sh
python3 -B tools/lab/engine/loopback.py prepare
```

For a hardware test, physically connect a line output back to a line input. Disable direct monitoring and any other software that routes the input back to the output. Keep the output level low. Run the command printed by the script, select the appropriate ports and record one take from time zero for just over two seconds. Click **Copy path (Скопировать путь)** and close the window.

```sh
python3 -B tools/lab/engine/loopback.py measure "/путь/из/окна/Base.ardour"
```

The script compares three sections of the recording and detects polarity inversion, unstable offsets, ambiguous matches, missing signals and clipping. To verify the suggested value, run the original example again with `--latency-frames N` appended to the command. Use only the measured latency remaining after JACK compensation. The default is 0 and the allowed range is 0 to half a second. The engine skips N source samples at the start of the region and captures an extra tail when you stop. If the return arrives early, check the driver’s latency compensation.

Hardware validation requires repeatable loopback measurements with a residual offset of at most one sample, zero XRUNs during recording and a successful take after physically reconnecting the device. Verify the take at the original sample rate and block size. Virtual test results cannot establish how an audio interface will perform.

## Control and reproducible tests

Add `--mcp` for stdio or `--lua /путь/к/script.lua` to run a script once. A Lua call looks like `daw.cue.go({index=0})`. The table lists 15 basic operations. Including [music](gpui-music.md) and [workspace control](../../../rust-daw/docs/control.md), the live window provides 41 commands. Indices start at zero.

| Task | Operations |
|---|---|
| Reading and saving | `session.status`, `session.regions`, `session.save` |
| Transport | `transport.play(playing)`, `transport.seek(frame)`, `transport.auto_play(enabled)` |
| Tracks and history | `mixer.gain(track,gain)`, `mixer.mute(track,muted)`, `edit.undo`, `edit.redo` |
| Subtitles | `cue.list(first)`, `cue.go(index)`, `cue.scope(track)`, `cue.lead(ms)`, `cue.visible(visible)` |

Get track IDs from `session.status`. The `cue.scope` command also accepts `project`. Gain is linear. Starting and stopping recording and selecting ports are local actions only. During recording, only read operations are available. The `DAW_MCP_READ_ONLY=1` setting further restricts MCP.

Version 1.5 of the JACK [host protocol](surfaces.md) adds the local commands `live.ports`, `live.output`, `take.start` and `take.finish`. A single [libardour](https://github.com/Ardour/ardour/tree/22ed8656c2533e325322ff11831448e5123e0d4b/libs/ardour) graph handles input and output. The control channel carries state, commands and meter readings. Audio blocks stay in the graph. A separate host profile sets `jack.max-client-ports = 2048` and `jack.locked-process = false` in PipeWire. Global settings stay unchanged.

You need a Waf build tree with JACK, Dummy and LV2, the GPUI bundle with the host, the Studio CLI, the standard `ardour9-export`, bwrap, PipeWire, WirePlumber, the JACK CLI, FFmpeg and dbus-run-session. Window tests also require Xvfb, XTest and Vulkan. In the installed-tree example, you can replace `local/Studio/bin` with the path to the built CLI tools.

```sh
p=local/GPUI
host="$p/host/dawlab-engine"
python3 -B tools/lab/engine/test_loopback.py
python3 -B tools/lab/engine/test_live.py --host "$host" --studio-bin local/Studio/bin --series --quantum 512
python3 -B tools/lab/engine/test_live.py --host "$host" --studio-bin local/Studio/bin --stress --quantum 1024
python3 -B tools/lab/engine/test_live.py --host "$host" --studio-bin local/Studio/bin --ace --long
python3 -B tools/lab/engine/test_live_ui.py --fixture "$p/examples" --client "$p/bin/daw-lab" --host "$host" --trim
```

The [graph test](../../../tools/lab/engine/test_live.py) checks region IDs and positions, verifies that no XRUNs occur during measurement, reopens the session and checks the length of an export made with stock Ardour. The [GPUI test](../../../tools/lab/engine/test_live_ui.py) clicks buttons and presses keys in a separate Xvfb instance, queries state through MCP, stops the server during a take, compares the recovered files after the next recording and checks a separate launch with Lua and an external ASS file. Without `--trim`, the test measures the uncorrected latency of the virtual loopback. Both tests use a private server with no access to the audio interface.

The `--series` option records 24 short takes at the same position, varying the timing of the request relative to the audio block. The test checks the boundaries and interior samples of all WAV files, skipping 1,024 samples at each edge after correction. The total XRUN count also includes graph rebuilds while the transport is stopped. The take counter («дубль») covers active capture. A gap during capture fails the test. Both readings are reported so you can compare runs.
