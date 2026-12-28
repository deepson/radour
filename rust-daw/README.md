# Radour · GPUI client

**English** · [Русский](README.ru.md) <!-- languages -->

[Main application](../README.md) · [Current plan and acceptance criteria](../doc/lab/plan.md)

Radour is the working name of an independent, free, open-source reimplementation of Ardour 9.8 in Rust and GPUI. We thank the Ardour developers for the source code, architecture and interface. This build is released independently of the Ardour project.

**Radour 0.4.1** · [Build from source](../doc/lab/build-linux.md) · [Roadmap](../ROADMAP.md) · [Palettes and dialogs](../doc/lab/lanes/gpui-workspaces.md) · [Next steps](../doc/lab/next-three.md). Once the project is installed, run `./run.sh --gpui --cinema` from the root of the Git repository. Cargo package names and paths to older profiles are unchanged.

**Prototype as of December 18, 2026.** This directory contains a working experimental editor for Linux x86-64, Rust sources and code for new modules in the Ardour 9.8 fork. The editor and the fork currently build separately. We’ve ported the fader calculations to the editor and are still testing the pin mapping code separately in the core. The [.ardour editing mode](../doc/lab/lanes/gpui-timeline.md) opens real audio regions and saves changes to a separate project. With a local build, run `./run.sh --gpui --example` from the root of the fork. Dry mono audio is available. A [separate libardour client](../doc/lab/lanes/gpui-native.md) tests transport and faders. On Linux with PipeWire, run `./run.sh --gpui --example --overdub` to record over a backing track or `./run.sh --gpui --example --mic` to record without accompaniment. Click the button in the window to enable input. We’ve tested a virtual PipeWire source. Physical devices remain untested.

The [live editor](../doc/lab/lanes/gpui-workspaces.md#чтение-волны) now displays channels separately down to individual samples. Hold Ctrl and scroll to zoom the timeline. Drag the bottom edge of a track header to change the track height. Reading PCM on Linux requires libsndfile.

In [video editing mode V1](../doc/lab/lanes/gpui-video.md), the client links a FilmCraft sequence to an Ardour working copy. Run `./run.sh --gpui --cut` from the root of the fork. To create a sequence in your own session, use `--live --video ФАЙЛ` with `--montage`. Replace ФАЙЛ with the path to your video.

In [M3 workspaces](../doc/lab/lanes/gpui-workspaces.md), you can open the mixer below the timeline, move inserts, watch video and record takes. Run `./run.sh --gpui --workspace` from the root of the fork. For your own compatible project, use `--gpui --ardour файл.ardour --live`. Attach an external video with `--video файл.mkv`.

To try [music mode](../doc/lab/lanes/gpui-music.md), run `./run.sh --gpui --music` from the root of the fork. The client edits MIDI regions, notes and CC events in libardour and controls tempo, time signatures, buses and scenes. The Octet sampler runs as an LV2 instrument with Rust DSP and eight stereo outputs. Use `--blank` to start with an empty project or `--midi файл.mid` to import your own parts.

In [JACK recording mode](../doc/lab/lanes/gpui-live.md), the GPUI client uses the actual libardour processing graph. Run `./run.sh --gpui --example --live` from the root of the fork. All takes share one working copy. This mode supports stereo output, mono recording and up to 33 LV2 effects (7 ACE effects plus 26 from LSP, Calf and EQ10Q if the bundle is available). You can also read ASS/SRT subtitles, jump between dialogue cues, adjust faders, mute tracks, save and recheck the session in libardour. Use the main editor for other plugins.

[Specification](docs/spec.md) · [Plan](docs/plan.md) · [All scenarios](docs/parity.md) · [Team backlog](docs/backlog.en.csv) · [Fork](docs/fork.md) · [Name and licenses](docs/heritage.md)

![Editor, mixer, video and effects in the M3 tutorial session](docs/screens/m3-split.png)

## Get started in a minute

This standalone Rust example runs without libardour. After installing the dependencies, run the following command from the `rust-daw` directory.

```sh
./dev.sh run --locked -p daw-lab --
```

1. Press **Space** (Пробел) to play the eight-bar study. Click a track to move the playhead. Drag across the waveform and click **+3 дБ** (+3 dB). Compare the results on the track and the master. **Петля** (Loop) repeats the selection. **Следить · 8 с** (Follow · 8 s) enables smooth scrolling.
2. **Piano Roll** opens one bar of MIDI. Click to add or remove a note. Use −8 and +8 to switch octaves. In **Секвенсор** (Sequencer), you can edit four drum sounds and some of the melody notes in the same pattern. Drums 36, 38, 42 and 46 use channel 10 on export. **Экспорт MIDI** (Export MIDI) writes one bar in SMF format 0 at 480 PPQ.
3. Open **Микшер** (Mixer). Click the fader scale, try **Соло** (Solo) or **Молча** (Mute), and use the buttons to adjust the level in 1 dB steps. The built-in Gain and Drive processors affect audio. The output fader controls the combined audio and MIDI mix. The small graph shows the transfer curves for the selected range. Both curves are linear at zero. It does not perform spectrum analysis.
4. Select an insert, press **F2**, type a name and press Enter. Press **1** to select gain or **2** to select saturation. **Обход** (Bypass) disables both processors. Use **Z** and **Shift+Z** to undo and redo audio project edits. Press **/** to search ranges and use the arrow keys to move between them. Esc clears the temporary selection.
5. Click **Сохранить аудиопроект** (Save audio project) and **Экспорт WAV** (Export WAV). This creates a new JSON file and a 24-bit mono WAV file. The JSON file stores edits, markers and a PCM hash. The original source stays separate. The prototype does not yet warn you about unsaved changes when you close it.

In the prototype, tempo changes affect MIDI looping and the musical ruler. Audio stays in place. The demo’s bar labels reflect its original tempo of 120 BPM. The built-in synthesizer serves only to test the MIDI signal path.

## Open your own media

```sh
./dev.sh run --locked -p daw-lab -- --video examples/grid.mp4 --srt examples/grid.srt
./dev.sh run --locked -p daw-lab -- --video examples/grid.mp4 --wav examples/Etude.wav
./dev.sh run --locked -p daw-lab -- --wav examples/Etude.wav --samples examples --backend jack
./dev.sh run --locked -p daw-lab -- --backend silent --lua examples/pattern.lua
./dev.sh run --locked -p daw-lab -- --render preview.wav
```

- Launching without source files opens the demo. The **Сэмплы** (Samples) list shows WAV files from the directory you specify or from the examples directory next to the local build. Selecting a file opens a separate project window. Previewing audio in the browser, tagging samples and dragging them into a project are still planned.
- To restore a project, supply the same source media and `--state "DAW Lab-….json"`. For the built-in study, supply only the state file. You cannot combine `--state` and `--srt`. To create audio files in a specific directory, add `--out DIR`. The directory must already exist. The UI will not overwrite an existing output file with the same name.
- `--render FILE.wav` exports without opening a window or an audio device. Specify the path independently of `--out`. WAV files can have 1–2 channels, a sample rate of 8–96 kHz and a duration of up to 180 seconds. Stereo channels are summed and scaled by ½. Check the clipping indicator after export before using the file.
- On Linux, select the output with `--backend pipewire|jack|alsa|default|silent`. PipeWire is the default. If the device fails to open, the window switches to silent mode and the UI clock drives the playhead. Audio plays only on request.
- [Video](docs/video.md) opens through FilmCraft. For long videos without a separate WAV file, the demo’s audio clock runs silently for the first 180 seconds only. The .fcproj video edit and the JSON audio project are saved separately. The preview audio is loaded when you open the project and does not refresh automatically after video edits. Reopen the resulting MP4 for a final check.
- You can split and trim video, then export it with the original sound or a DAW mix starting at time zero. Replacing the soundtrack requires a mix long enough to cover the video and a filesystem that supports hard links. External SRT subtitles appear below the picture and in the log. Full ASS support, embedded streams, proxies and a separate picture-in-picture window are planned.
- The demo mixer has two mono sources and a master. Recording, MIDI input from devices, arbitrary tracks, buses and external ports, full pin routing, and third-party effects or instruments still need to be implemented. In this prototype, ranges refer to intervals in the source PCM. Moving regions together with their local curves is still planned. Custom window controls are available on the main window. This build has yet to be tested on actual macOS, Windows or Wayland systems.

## Control the application with Lua and MCP

```sh
./dev.sh run --locked -p daw-control
DAW_MCP_READ_ONLY=1 ./dev.sh run --locked -p daw-lab -- --mcp --backend silent
```

The first command prints the command catalog. Configure your MCP client to use the second command to launch the server over stdio. Give the client an absolute path, pass the arguments separately and set the variable in the environment. Omit the variable to enable editing. In that mode, commands can modify the project and start audio playback. The server opens its own window and cannot control an existing Ardour instance.

The separate early prototype provides 16 commands, three of which read state. See the [Lua example](examples/pattern.lua), [JSON examples and MCP configuration](docs/control.md) and [control specification for the full environment](docs/automation-api.md). Existing Ardour Lua scripts need adaptation. HTTP and arbitrary code execution over MCP are disabled. Use only trusted projects and scripts.

## Build or deploy

```sh
./dev.sh build --workspace --locked
./dev.sh test --workspace --locked
./dev.sh clippy --workspace --all-targets --locked -- -D warnings
./dev.sh run -p daw-lab -- --backend silent --samples examples
```

To use video, first build both daw-lab and daw-video in the same directory. By default, dev.sh uses the system Cargo installation. For development, you can prepare a local cache in local/rust-dev. A standard build goes into target/debug. A clean build requires access to crates.io and GitHub, plus Linux build tools and development headers, including pkg-config, clang/libclang, C/C++, ALSA, JACK, PipeWire, Wayland and X11. Cargo.lock pins the dependencies. Tested versions are Rust 1.100.1, GPUI 0.3.0 and CPAL 0.18.2. The build leaves audio server settings unchanged.

This directory is part of the full fork repository. The Ardour sources are one level up. See the [deployment history for the 0.2 package](docs/fork.md).

## Next steps

For the first integration test, open a copy of a real session through the libardour process, preserve its routing and timing, record another take and reopen the result in Ardour 9.8. Port the remaining components as you verify their behavior on the same data.

- [Test results](docs/verification.md) and [observations from an installed copy of Ardour](docs/ardour-today.md).
- [Architecture audit](docs/architecture-audit.md), [first port](docs/port.md), [pin maps](docs/pins.md), [plugin host and cache](docs/plugin-host-cache.md).
- New code uses [GPL-3.0-or-later](COPYING). Files from other projects retain their original terms and attribution. See the notes on the [project name](docs/heritage.md), [FilmCraft](upstream/filmcraft/NOTICE) and [craft-libs](upstream/craft-libs/NOTICE). This is a local development build. Public distribution requires a full dependency review.
