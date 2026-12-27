# DAW Lab handbook archive

**English** · [Русский](HANDBOOK.ru.md) <!-- languages -->

This edition covers the development setup, including bundle 67 and the old commands. For Radour 0.2, start with the [README](README.md) and the [build instructions](doc/lab/build-linux.md).

This is an independent experimental build for Linux x86-64. Thanks to the [Ardour](https://ardour.org/) contributors for making their code available. The application builds on the original editor and audio engine with additional C++ code and a Rust library. The native editor retains Ardour’s MIDI features, mixer, buses, port and pin matrices, plugins, Lua and editing tools. A [GPUI editor](rust-daw/README.md) is under development separately.

[Development log](doc/lab/progress.md) · [Plan and acceptance criteria](doc/lab/plan.md) · [Test results](doc/lab/verification.md) · [Collaboration and browser access](doc/lab/web.md) · [Technical audit](rust-daw/docs/architecture-audit.md)

## Getting started

Launch **Radour with Rust and GPUI** using `./run.sh --gpui --cinema`. The tutorial session uses a separate profile. For the standard layout, use `./run.sh --gpui --workspace`. [Appearance and windows](doc/lab/lanes/gpui-workspaces.md) · [Plan for three parallel workstreams](doc/lab/next-three.md)

### Native editor and DAW Lab bundle

With build 67 installed, run one of these three commands from the project directory.

| Command | What it does |
|---|---|
| `./run.sh --box` | Opens DAW Lab with the bundled LV2 plugins, Wine and yabridge. To use the saved Windows profile, run this command without any additional arguments. |
| `./run.sh --new-project` | Opens the wizard. For dubbing, choose **Два голоса** (Two voices). |
| `./run.sh --check-box` | Verifies the files and shows which directory is in use without opening the editor. |

These commands verify checksums and look for `DAW-Lab-Linux-67` in the project’s `local` folder, then alongside the project. If the directory is missing, they check for versions 66 and 65 in the same order. If you only have the archive, extract it and run `./start.sh` from the resulting directory. No additional system installation was needed on the test machine. The build depends on Linux x86-64 system libraries, including glibc 2.44.

Open the **new Rust and GPUI interface** with `./run.sh --gpui --workspace`. It requires JACK or PipeWire with JACK support at 48 kHz. The tutorial session opens as a fresh copy. **F3** shows the editor, **F4** the mixer, **F5** both together, **F6** the device chain and **F7** video. The [M3 screenshots and guide](doc/lab/lanes/gpui-workspaces.md) explain the layout and the limitations of the live client.

[Windows VST in GPUI, channel cards and automation steps](doc/lab/lanes/gpui-windows-vst.md). In **Сессия → Плагины и Windows VST…** (Session → Plugins and Windows VST…), choose **~/.wine** or the directory of an existing prefix. GPUI runs Windows VST2/VST3 plugins for x86-64 using the bundled Wine and the [DAW Lab host](tools/lab/winhost/README.md). Grouping and priority settings are under **Настроить хост…** (Configure host…). Use **F6 → Раскрыть все** (Expand all) to work with the [native plugin editors in the chain](doc/lab/lanes/gpui-bridge-and-views.md) at the same time.

Try **editing directly on the waveform** with `./run.sh --gpui --edits`. The [tutorial track](rust-daw/docs/screens/ui-edits.png) already has fades, gain points and a transition between takes. In **R** mode, select a word and drag up or down inside the selection. **G** shows envelope points and **A** switches editing to the track fader. [Gestures and keyboard shortcuts](doc/lab/lanes/gpui-workspaces.md#регионы-и-автоматизация).

In the [waveform editor](doc/lab/lanes/gpui-workspaces.md#чтение-волны), drag the bottom edge of the track header, hover over the waveform and press **Z** to see individual samples. **Лог** (Log) makes quiet sounds easier to see. **RMS** shows the root mean square amplitude inside the peak outline.

Open [Video editing V1](doc/lab/lanes/gpui-video.md) with `./run.sh --gpui --cut`. F7 shows the monitor. Shift + ← and Shift + → move the playhead one frame at a time. Each edit saves the linked picture, soundtrack and dialogue cues in the working copy. To export a closed copy, use `./run.sh --video-export "проект.ardour" "фильм.mp4"`.

Start [Music in GPUI](doc/lab/lanes/gpui-music.md) with `./run.sh --gpui --music`. Press Space to hear the keys and the Octet sampler. Use `--music --blank` for an empty project. To import MIDI, use `--music` with `--midi файл.mid`. This requires JACK or PipeWire with JACK support at 48 kHz. The guide covers the piano roll, scene control, drum replacement, WAV export and opening the session in the full editor.

To record in [GPUI with the libardour graph](doc/lab/lanes/gpui-live.md), run `./run.sh --gpui --example --live`. JACK or PipeWire with JACK support must be running. The example includes an embedded dialogue cue. Choose an input and a stereo output, press Alt+→ to jump to the cue and click **● Запись** (Record). Press Space to save the take in the working copy. The built-in processors and selected ACE LV2 plugins are available while recording.

In the separate [GPUI editor](doc/lab/lanes/gpui-timeline.md), run `./run.sh --gpui --example --overdub` to record over a backing track through PipeWire. Use headphones, choose a position, click **● Под фонограмму** (Record over backing track) and press Space to stop. You need an installed GPUI build with the libardour host. Recording creates a separate copy. In this mode you hear dry mono audio without plugins. For a session with plugins, use `./run.sh --gpui --ardour "/путь/к/сессии.ardour" --overdub --bwf` to record a separate WAV file with the playhead position.

From the Git project root, run `./run.sh` for a normal launch or `./run.sh --demo` for the tutorial session. In the Studio directory, use **start.sh** and **start-demo.sh** respectively. In the KDE file manager, choose **Выполнить** (Run). On first launch, the application offers to walk you through setup. The Linux profile is in `$XDG_CONFIG_HOME/dawlab9`, usually `~/.config/dawlab9`. The cache is also separate. You do not need to copy settings from an existing Ardour installation. Plugins that use their own directories still have access to their presets and licenses.

The portable version includes a [new project wizard](tools/lab/dub_template/README.md). Open **bin/dawlab-new-project**. Choose **Пустая сессия** (Empty session) or **Два голоса** (Two voices). The second template includes a voice bus, M&E ducking and a shared room reverb return. You can choose an ASS/SRT file, roles and a lead-in. The wizard creates a 48 kHz project in a new folder. Check the input connections and the Master output. To use Windows VST plugins with a saved profile, click **С Windows VST…** (With Windows VST…) or run **start.sh** without arguments and open the new session from the editor.

The Git project includes a tutorial example. Run **start-demo.sh** from Studio or open **Examples/Studio/Studio.ardour** from the application. If the first-run wizard leaves you on the session creation screen, choose **Открыть** (Open). The example includes two roles, six dialogue cues, a separate track with a short musical study, a MIDI instrument, a built-in equalizer and a compressor. The voice tracks are empty so you can record on them. Recording inputs are initially disabled. To record a take, connect a microphone through the track’s standard input.

Before working with your own material, save a separate copy of the project and close it in any other instances of Ardour. Do not open the same folder in two applications at once. The collaboration prototype is still separate.

**Recording with automatic punch-in and punch-out.** Let the transport run a little past the end of the line, then press Stop and move on to the next take. At high latency, pressing Stop and immediately seeking can sometimes cut off the end of a recording. If you changed connections before saving, check them again the next time you open the session. [Test details](doc/lab/verification.md).

## Plugins on Linux

The local bundle includes LSP, Calf and EQ10Q. In a standard build from Git, their availability depends on your system. Open **Окна → Хосты плагинов…** (Windows → Plugin hosts…). In the manager, use **Настройки запуска…** (Launch settings…). In the mixer, use **Хост этого плагина…** (Host for this plugin…). For native effects, leave the mode on automatic for now. If you require a separate host and no bridge is available, the insert will be unavailable when the session loads. [Step-by-step guide to EXE installers, Wine and latency checks](doc/lab/distribution.md).

Starting with build 63, the application rechecks compatibility between Wine and the prefix before running **Установить из EXE…** (Install from EXE…). Wine Staging is bundled. If you choose an external Proton installation, use its `proton` script and a separate, prepared `pfx`. Check the installer path and run only files you trust. The installer runs with the regular permissions of your Linux user account.

## Recording your first take

1. Select the header of the **Ника** (Nika) audio track. Keyboard shortcuts work in the editor. If a text field has focus, return focus to the editor.
2. Press **Alt + End** or open **Транспорт → Реплики → Реплики…** (Transport → Dialogue cues → Dialogue cues…). The file is already embedded in the tutorial session. For your own project, choose an ASS, SSA or SRT file and click **Применить** (Apply).
3. In track mode, set **Опережение** (Lead-in). With a lead-in of 2 seconds, a cue at 3.5 seconds takes you to 1.5 seconds. **Сдвиг субтитров** (Subtitle offset) moves all cues in the selected scope. The offset can be negative. Positions before the start of the project are clamped to zero.
4. Close the window and press **Alt + Page Down**. Playback starts if **Автовоспр.** (Auto-play) is enabled. **Автовход** (Auto Input) still controls monitoring only. Cue navigation is blocked while the transport is globally armed for recording. You can leave individual tracks armed.
5. Press **Alt + Home** to select just the line, without the lead-in. This creates a standard time range in the editor. You can loop it, punch in or process the line. Use Ardour’s standard recording shortcuts.
6. Press **Ctrl + S**. A copy of the subtitles and the track settings are saved in the Extra section of the session file. Cue navigation still works after you move the session without the original ASS file. Use **Перечитать** (Reload) to explicitly refresh the copy from disk.

## Keyboard shortcuts

| Action | Active audio track | Entire project |
|---|---|---|
| Dialogue cue window | Alt + End | Select **Проект** (Project) in the window |
| Next line | Alt + Page Down | Ctrl + Alt + Page Down |
| Previous line | Alt + Page Up | Ctrl + Alt + Page Up |
| Return to the selected line | Alt + Insert | Ctrl + Alt + Insert |
| Select the time range | Alt + Home | Ctrl + Alt + Home |
| Video monitor with subtitles | Ctrl + Alt + End | Shared window |
| Find a cue in the log | Ctrl + F in the cue window | Searches the current scope |
| Selection gain and transitions | Ctrl + Alt + G | Selected tracks or fader automation lanes |
| Raise or lower the selection’s gain | Ctrl + Alt + = or Ctrl + Alt + − | 1 dB steps |

**Recording another take.** Select a cue, record the line and stop the transport. Disarm global recording. Press **Alt + Insert**, even if the playhead has already reached the next line. The playhead returns to the same cue with the active track’s lead-in. If **Автовоспр.** (Auto-play) is enabled, playback starts. To record another take, explicitly start recording again. Each track and the project have separate cue navigation histories. Seeking manually, loading a new list or reopening the session clears the selection. If there is no selected line to return to, the command leaves the playhead where it is.

Time-based editing also works on music regions. If KDE intercepts a shortcut, use **Транспорт → Реплики** (Transport → Dialogue cues) or reassign the action in Ardour’s keyboard shortcut settings.

In the **Транспорт** (Transport) menu, enable playhead tracking, then enable **Плавное слежение и переходы по таймлайну** (Smooth tracking and timeline navigation). Turn off fixed playhead mode if it is enabled. During playback, scrolling to the next page begins when the playhead reaches about 80% of the view width and takes 320 ms. The direction reverses during reverse playback. Jumping to a cue moves the transport immediately. If the target is off-screen, the editor scrolls smoothly to it over 240 ms. Dragging or scrolling manually interrupts the animation. Leave the option off for standard paging.

## Choosing speakers and where to display the text

The entire session shares one document. **Replacing the file changes it for every role.** The project cue list has its own filter. Tracks without custom settings inherit the project settings. If you first import a file on a single track, highlighting is enabled only on that track. To enable it on all tracks, select **Показать на таймлайне** (Show on timeline) in project mode.

If **Имя дорожки = роль** (Track name = role) is enabled and the regex is empty, the application looks for a case-insensitive match in the ASS role names. If there are no matches, it shows all lines. A nonempty filter takes precedence. For example, `^(Ника|Ян)$` selects two specific roles, `(?i)^ника$` ignores case and `^$` keeps only lines without a name. The search uses the speaker field. SRT has no separate role field, so the search uses a label such as “Ника: привет” (Nika: hello) at the start of a line or a `<v Ника>` tag. Without a speaker label, the role is empty. The log retains the label in the text.

- **Отдельная полоса реплик** (Separate cue lane) places the prompts below the track. You can adjust the lane height. With this option off, prompts appear over the track. Clicks pass through to the audio regions.
- Double-click a line to move the playhead to the start of its lead-in. Simultaneous cues remain separate lines. Navigation does not wrap at the end of the list.
- On a track, **Убрать** (Remove) restores inheritance. In project mode, it removes the embedded document and role settings. The original file stays on disk.
- To restore the previous filter, lead-in, visibility or source document, press **Ctrl + Z** in the editor. Press **Ctrl + Y** to redo the action. A single undo reverses the switch from ASS to SRT and all associated role changes. The previous file does not need to be on disk.
- Cue settings cannot be changed during recording. If another thread is already saving the session, wait for it to finish and try again.
- The document limits are 32 MiB and 100,000 cues. The log displays text without formatting commands. The video monitor has access to the original file with its styles.

### Finding a line and checking takes

Suppose you need Nika’s second line containing “дверь” (door). In the cue window, press **Ctrl + F**, enter “дверь” and type “Ника” in the role field at the bottom. The search is case-insensitive. The regex at the top defines the saved set of cues. The fields below search within that set. **Очистить** (Clear) clears the search. If there are unsaved changes in the settings, apply them or click **Сбросить** (Reset).

Each page shows up to 200 lines. Double-click a line or press Enter to move the playhead to the start of its lead-in. **Предыдущая** (Previous) and **Следующая** (Next) navigate all search results. The editor shortcuts use the full saved filter. **Следить** (Follow) highlights the current cue during playback. Clear the checkbox to scroll manually.

In the separate cue lane, turn on **Дубли** (Takes). A ×2 label means two audio regions in the current playlist intersect the line. Muted layers count too. Splitting a single take within the line also produces two intersections. A short interval may show a dot instead of a number. Use these indicators to find empty intervals. Listen to the take to check its quality and completeness.

### Sharing a project

The session stores the text and the original file path. If saving history is enabled, old cues may remain in `.history` after replacement or removal. Backup files with the `.bak` extension and earlier snapshots may also contain the text. **Убрать** (Remove) changes the current document and preserves the option to undo. If you only need the track layout and routing, create a **session template**. DAW Lab excludes the subtitle section from that template. Check track names, comments and other data separately before sharing.

## Video

Press **Ctrl + Alt + End** to open the video monitor. In the tutorial session, click **Открыть сохранённые файлы** (Open saved files). You can also select **Examples/Studio/Studio.mkv** or your own local video manually. For subtitles, choose the project cues, a separate file or a text track in the video container. The video monitor is silent. The Ardour session plays the audio. Timing follows the session position and frame timestamps. You do not need to match the session FPS to the film for this window.

**Поверх окон** (Always on top) keeps the monitor visible. Enable **Без рамки** (Borderless), then right-click or press Esc to bring the controls back. Closing the window stops decoding. After reopening the session, click **Открыть сохранённые файлы** (Open saved files). The instant.xml file stores absolute paths, the subtitle source, stream number, video start position and display modes. The monitor waits for you to open the files explicitly, even when the project has saved paths. If you move the files, select them again. If you replace the video, check that the text stream number still corresponds to the language you want. Text tracks are indexed in the background. This can take time on a long video. Hardware decoding, proxy caching and bitmap PGS/DVD subtitles are not yet available. Ardour’s standard video timeline and external monitor work separately.

You can also create a preview proxy. Wait for the background job to finish or cancel it. The original video remains available. Frame timestamps are preserved, including those in variable-frame-rate videos. Exports still use the original file.

## Gain editing and the mixer

To bring up a quiet word, for example, select its time range and press **Ctrl + Alt + G**. Choose the region envelope, add 2 dB and set the transitions to 10 and 25 ms. Listen in context and compare with the original using Ctrl + Z and Ctrl + Y. For a line split across several regions, transitions are measured from the outer edges of the entire selection.

To change the level of the whole track over the same interval, choose fader automation. An empty curve in manual mode gets anchor points at the original level and switches to Play. The change also affects future clips in that range. The reset to 0 dB checkbox resets the selected curve within the interval. Undo restores the exact original curve.

- Select part of an audible region. Press **Ctrl + Alt + =** for +1 dB or **Ctrl + Alt + −** for −1 dB. This changes the region envelope within the selection, with transitions of up to 5 ms at the edges. You can edit several lines on the selected tracks in one operation. Press Ctrl + Z to undo. Where takes overlap, you can confirm that you want to process all available layers, including inaudible ones. Locked regions are skipped.
- Right-click a plugin and choose **Подпись и назначение…** (Label and assignment…). To select several inserts, hold Ctrl while selecting them. **Полосы автоматизации** (Automation lanes) opens the parameters for the selected insert. Example labels include “Гул 80 Гц” (80 Hz hum) and “Согласные” (Consonants). The tooltip retains the original name. Leave the field empty to reset it.
- Open the track’s **A** menu to show automation when a control is touched and pin the last available parameter. In the generic plugin editor, use the mode menu next to the parameter. An external plugin window must tell the host when a control is touched.
- You decide whether to enable external access. The build includes an [experimental MCPHttp control surface](libs/surfaces/mcp_http/README.md). The GPUI client has a separate implementation of [local stdio MCP and Lua](rust-daw/docs/control.md). Work on making all commands available through a single API is still in progress.

## Managing dialogue cues through MCP

In the control surface settings, enable **MCP HTTP Server (Experimental)** only while working with a trusted client. Unless you changed the port, set the client address to `http://127.0.0.1:4820/mcp`. Other local processes can connect. This experimental control surface has no authentication. Use a copy of the session for testing.

1. Call `cues_list` with `{"limit":5}`. To get the currently active cues, pass `{"activeOnly":true}`. To select one role, first look up the ID in `tracks_list`, then pass `trackId` as a string. Omitting it applies the project filter.
2. Take the `cueId` from the response. In the editor, call `cues_locate` with that `cueId` and the same `trackId` if you supplied one. The jump respects the lead-in and **Автовоспр.** (Auto-play). The command is rejected while global record arm is enabled or recording is in progress. Jumping to a cue leaves the editor selection unchanged.
3. In the standalone Lua host, only a snapshot of the cues taken when the control surface was enabled is available. After editing the cues, restart the surface to refresh the snapshot. Jumping to a cue requires an editor with an active event loop.

## Building

Run `tools/lab/build.sh` from the repository root. Use `PREFIX` to set the installation directory, `JOBS` to control parallelism and `RECONFIGURE=1` to force reconfiguration. A new project installs to local/Studio inside the repository. An existing build with a sibling Studio directory keeps its current path. The build uses C++17, Waf and Cargo with a lockfile. The additional monitor requires pkg-config, libavformat 62+, libavcodec 62+, libavutil 60+, libswscale 9+ and libass 0.17+. You also need the dependencies for a standard Ardour 9.8 build with NLS, GNU gettext and the audio backend headers. The configuration was tested on Linux x86-64. Use `python3 tools/lab/make_demo.py local/Studio/Examples/Studio` to safely create a new example in an empty location. The command will not overwrite an existing folder.

For source code license terms, see [COPYING](COPYING), [COPYING for the new modules](rust-daw/COPYING) and the headers of individual files. [Origins and restrictions on use of the name](rust-daw/docs/heritage.md). This build is intended for local development and testing.
