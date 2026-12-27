# Music in GPUI and Ardour · M2

**English** · [Русский](gpui-music.ru.md) <!-- languages -->

Linux x86-64 version, 18 December 2026. You need JACK or PipeWire with JACK running at 48 kHz. Turn down your monitors before testing. The example opens with the transport stopped.

## The first two minutes

```sh
# From the root of the Radour repository
./run.sh --gpui --music
```

1. Select the master output at the top. Press Space to hear the keys and eight drum parts. Press Space again to stop the transport. **Home** returns to the start. Click a ruler mark above the keys to move the playhead using Ardour’s tempo map.
2. Select **Keys** or **Octet** on the left. The example repeats one bar eight times. The linked-repeat indicator («Связано × 8») means that editing the MIDI source changes all eight repeats. Use the number keys to select regions. A yellow outline marks the current one. For independent bars, run `./run.sh --gpui --music --blank`. This gives you two empty eight-bar parts in which each note has its own position.
3. Stop the transport. Click an empty space to enter a note, click a note to select it or right-click for the actions menu. In Octet, clicking a selected hit again also deletes it. **Delete** and **Backspace** delete the selection. Use the controls at the bottom to move the selected note by one step, transpose it by semitones, change its length or velocity or snap it to the grid. The grid switch cycles through 1/16, 1/32 and 1/8. Use the adjacent arrows to move between pages. Use **−8va / +8va** to shift the visible pitch range.
4. Click **Velocity** at the bottom to switch to CC1, 7, 10, 11 or 64. Click the lane to set a value at a step or right-click to remove a point. The channel shown on the **Channel (Кан.)** button applies. Internal channel numbers in the API start at 0. The buttons next to BPM adjust the constant tempo. Click the time signature to cycle the numerator from 1 to 7 while keeping the denominator. Changing the time signature moves the bar lines but preserves note and region lengths in quarter notes. The editor prevents a single value from overwriting a complex map.
5. Click **▶ 1** or **▶ 2** in the scenes section. Ardour’s TriggerBox handles quantization, so you may hear the change at the start of the next bar. The green button indicates the requested row. **■ Scenes (■ Сцены)** returns to the arrangement and **■ Stop (■ Стоп)** stops the transport. Blank projects and MIDI imports omit the demo scenes.
6. Use **− / +** to adjust the buses in 1 dB steps. Click the number to set the fader to −∞ and click it again to return to 0 dB. **Ctrl+Z** undoes the last change and **Ctrl+Shift+Z** redoes it. The command history applies to the current window. **Ctrl+S** saves the copy. When you close the window normally, the application saves any remaining edits and reopens the session in a verification process.
7. Click **Copy path (Скопировать путь)** at the bottom. The file is in `local/GPUI/exports/dawlab-…/Music/Music.ardour`. Each GPUI launch works on a new copy. To return to your music, pass the path to your copy. Opening the template with `--music` starts a new project.

```sh
# From the root of the Radour repository
song="/полный/путь/Music.ardour"
./run.sh --gpui --ardour "$song" --live
```

Your latest changes are in a new copy. Use the path to that copy for the next two commands. Close the GPUI window first.

```sh
./run.sh --music-wav "$song" "$HOME/Music/mix.wav"
./run.sh --music-editor "$song"
```

`--music-wav` exports the session range through the DAW Lab engine to a new float32 WAV file at the project sample rate. The output directory must already exist. The renderer works on a closed GPUI copy, uses a temporary profile, refuses to overwrite an existing WAV and checks that the plugins are allowed. The «Dummy MIDI» line reports how many events arrived in the offline buffer out of timestamp order. This backend accepts the events and sorts them when reading.

`--music-editor` opens the full GTK editor with the path to Octet. This editor works directly on the file you pass to it. Use it to connect your own VST plugins, edit all pins, draw complex tempo maps and create new scene slots. Adding a third-party processor may prevent GPUI from reopening the session. Keep the original version alongside it.

## Your own notes and sounds

```sh
./run.sh --gpui --music --midi "$HOME/Music/song.mid"
./run.sh --gpui --music --blank --kit "$HOME/Music/Kit"
```

Use `--kit` with the demo, `--midi` or `--blank`. Start by replacing one file. Missing sounds keep their factory defaults. Use mono or stereo PCM16 WAV files at 48 kHz, up to 5 seconds per sound. The data is embedded in the LV2 state in the project directory. To move the project, copy the **entire directory**, including `plugins` and `interchange`. A separate Ardour installation also needs the plugin itself from `local/GPUI/host/lv2/octet.lv2`.

| File | MIDI | Outputs | Bus |
|---|---:|---|---|
| Kick.wav | 36 | 1–2 | Kick |
| Snare.wav | 38 | 3–4 | Snare |
| Closed.wav | 42 | 5–6 | Closed |
| Open.wav | 46 | 7–8 | Open |
| Low.wav | 41 | 9–10 | Low |
| Mid.wav | 43 | 11–12 | Mid |
| Clap.wav | 45 | 13–14 | Clap |
| Crash.wav | 49 | 15–16 | Crash |

Octet plays up to 32 voices. The open and closed hi-hats mute each other. Each of the eight stereo outputs feeds only its own bus. The analyzer at the bottom shows the higher level of the first two master channels in each of 32 bands, using a 2048-point FFT. Octet’s built-in meter appears above the buses.

The template importer reads SMF 0/1 files with metrical timing up to 4 MiB. Channel 10 goes to Octet and the other channels are combined on Keys. Octet plays only the eight note numbers in the table. MIDI channel messages are preserved with timing converted to 1920 ticks per quarter note. Track metadata and SysEx are omitted from the instrument parts. The importer supports a constant time signature and tempo changes in steps at whole quarter-note positions that coincide with a beat. The limits are 40,000 channel messages and 1024 tempo points. Use the full editor to preserve separate SMF tracks, arbitrary maps and devices.

## Control and verification

**MIDI Clock** enables transmission from the current process’s `MIDI Clock out` port. Connect it explicitly in the JACK graph. Closing the window resets the setting. Recording can only be started locally. Live mode retains the [M1](gpui-live.md) restrictions on external connections, processors and plugins. Music operations are blocked during recording. A single GPUI snapshot supports up to 4096 MIDI regions and fewer than 50,000 visible notes and CC points combined, including repeats. The response size limit is 4 MB. The full editor supports larger sessions.

Use `./run.sh --gpui --music --mcp` or `--lua файл.lua` to access the shared live-mode command catalog, including the [M3 update](gpui-workspaces.md). For read-only MCP access, set `DAW_MCP_READ_ONLY=1`. The [catalog](../../../rust-daw/crates/control/src/lib.rs) defines types and ranges. `music.snapshot` returns the tempo map, time signature, regions and their sources, output pins, buses and scene numbers. `session.status` reports the position in samples and ticks, spectrum, meter readings, requested scene and sync mode.

| Command | Main arguments |
|---|---|
| `music.add` | `clip, tick, key, channel, length, velocity`. The tick is relative to the start of the region. |
| `music.change` | The same fields as for adding a note, plus the new `to, pitch` values. The tick, key and channel identify the original note. |
| `music.notes` | `clip, mode, before, after`. See the [Lua and MCP reference](../../../rust-daw/docs/control.md#note-groups) for group editing. |
| `music.quantize` | Quantize selected events with separate step sizes for the start and end. [Arguments and Lua example](../../../rust-daw/docs/control.md#quantization-and-chords). |
| `music.remove` | `clip, tick, key, channel` |
| `music.cc` | `clip, tick, channel, controller, value`. A value of −1 deletes the point. |
| `music.tempo`, `music.meter` | `bpm` from 30 to 300 or `beats` from 1 to 16 for a simple map. |
| `music.locate` | Absolute session `tick`. Seeking during playback resumes playback at the new position. |
| `music.bus` | `bus, gain`. A linear gain of 1 corresponds to 0 dB. |
| `music.scene` | A zero-based `row`. Use −1 to stop scenes. |
| `music.clock` | `enabled` for the current process. |

The [sample Lua script](../../../tools/lab/music/beat.lua) adds a kick on every quarter note for eight bars. To run the test, use `./run.sh --gpui --music --blank --lua tools/lab/music/beat.lua`. The version below omits the check on the number of hits.

```lua
local m = daw.music.snapshot({})
local drums
for _, c in ipairs(m.clips) do
    if c.octet then drums = c.id end
end
assert(drums)
daw.music.tempo({bpm=110})
for i=0,31 do
    daw.music.add({clip=drums,tick=i*1920,key=36,channel=9,length=360,velocity=98})
end
daw.session.save({})
return daw.music.snapshot({}).bpm
```

## Building and rerunning the test

You need prepared Waf, Studio and GPUI trees. Cargo builds the client. The Rust implementation of Octet’s DSP is linked with an LV2 adapter. The shared mixing graph, time maps, triggers and MIDI models belong to libardour. The RTA module reads from the native Delivery ring buffer. FFT analysis, LV2 rendering and serialization run outside the audio processing cycle.

```sh
tmp=$(mktemp -d)
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/rust-daw/target}"
cargo build --locked --manifest-path rust-daw/Cargo.toml -p daw-lab
cargo build --locked --manifest-path rust-daw/Cargo.toml --release -p daw-lab-octet
python3 -B tools/lab/engine/build.py "$tmp/host"
python3 -B tools/lab/music/kit.py "$tmp/host" "$CARGO_TARGET_DIR/release/libdaw_lab_octet.a"
python3 -B tools/lab/music/make.py "$tmp/Music" "$tmp/host"
python3 -B tools/lab/music/test_import.py "$tmp/Music" "$CARGO_TARGET_DIR/debug/daw-lab" "$tmp/host/dawlab-engine"
python3 -B tools/lab/music/test_music.py "$tmp/Music" "$tmp/host"
```

To test an installed bundle, you need Xvfb, JACK, PipeWire, WirePlumber, D-Bus, bubblewrap, Vulkan, the JACK headers and stock Ardour 9.8 with `/usr/bin/ardour9-export`. The previous block sets `tmp`. If you use a separate Mesa installation, add `--lavapipe` followed by its installation root.

```sh
g=local/GPUI
python3 -B tools/lab/engine/test_live_ui.py --tree . --fixture "$g/examples" \
  --client "$g/bin/daw-lab" --host "$g/host/dawlab-engine" \
  --music --launcher --report "$tmp/report"
python3 -B tools/lab/music/test_music.py "$g/examples/Music" "$g/host" --report "$tmp/report"
python3 -B tools/lab/test_gui.py --music "$g" local/Studio
```

The last test starts the full editor with the virtual Dummy backend, checks that Octet loads, verifies playback and saving, then compares the PCM with the output of stock Ardour on the original example.

These scenarios cover A05–A07, P1-A09, MCP-03, MIDI-04/05/09, ROLL-01…06, TIME-01/02, INST-01/02/04, CUE-01/03/04, LIB-01/06, PIN-08, METER-03 and SYNC-04. The M2 software criteria and progress toward full parity are [tracked separately](../plan.md).
