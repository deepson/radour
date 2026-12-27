# Render a saved playlist to WAV

**English** · [Русский](playlist-render.ru.md) <!-- languages -->

To hear an edited voice track before track effects or check a project after moving it, render the active audio playlist directly from the `.ardour` file. These commands run locally. They do not start libardour, a graphical interface, JACK, or any of the session’s scripts or plugins.

## Example

Run these commands from the installed Radour directory containing `run.sh`. Supply the path to your snapshot and choose an ID from the track list. The second command uses a track ID from the Studio tutorial session. Choose a new output filename.

```sh
session=local/GPUI/examples/Studio/Studio.ardour
./run.sh --gpui --list-playlists "$session"
./run.sh --gpui --render-playlist "$session" 213 --out voice.wav
./run.sh --gpui --render-playlist "$session" 213 --out phrase.wav --range 108000 172800
```

From the GPUI bundle directory, use `./start.sh` in place of `./run.sh --gpui`. For a Rust-only build, use `rust-daw/dev.sh run --locked --release -p daw-lab --bin daw-lab --` followed by the same arguments.

The JSON listing includes the session sample rate (`rate`), a flag indicating whether recovery files were found (`recovery`), and a `tracks` array. Each entry gives the track ID, name, region count and mute state. Names can repeat. Use an ID from the same version of the project.

By default, the render spans sample zero through the end of the last region, including any leading silence and the time occupied by muted regions. For `--range`, specify the first sample to include and the first sample to exclude, both in session samples. At 48 kHz, the example covers 2.25–3.60 seconds, exactly 64,800 audio frames. Gaps between regions and any time outside them render as silence. Sample zero in the new WAV corresponds to the start of the selected range. The render preserves the original sample rate and channel order. The default output is a float32 WAV without normalization, a BWF timestamp or peak limiting.

The command reads saved values. Check the editor for unsaved changes. Use a complete local copy with stable media and no recording in progress. If you find `.pending` or `.reclog`, finish recovery in the copy first. The renderer creates a temporary file next to the destination. Before making the WAV available, it rechecks the snapshot text and path, looks again for signs of an unfinished recording and verifies every source it used. On Linux, this includes the device, inode, size, content modification time and metadata change time. Replacing a file causes the render to fail even if the size and modification time stay the same. These checks do not lock out other applications or replace a file system snapshot. The renderer cannot detect changes made after its final check.

## Post-fader track output

The `--render-strip` and `--analyze-strip` commands follow one saved route through to its main outputs. Use them to compare the original edit with the sound after trim, polarity, fader gain, mute and panning. Use the same range boundaries for both operations. This signal excludes the master, other tracks and bus returns.

In the Base tutorial session, both measurement points give the same two channels and about −10.59 LUFS-I. Use this as a reference for a signal path with neutral settings. Choose new filenames for both the output and the profile.

~~~sh
session=local/GPUI/examples/Base/Base.ardour
./run.sh --gpui --list-playlists "$session"
./run.sh --gpui --analyze-playlist "$session" 213
./run.sh --gpui --analyze-strip "$session" 213 --profile after.jsonl --edges voice
./run.sh --gpui --render-strip "$session" 213 --out after.wav --bwf --format s24
~~~

The report’s `point` field is `playlist` before the mixer and `strip` at the track output. If you render with `--normalize`, the initial analysis and the final verification will show different loudness readings. Loudness is measured across all output channels at the selected point. Format, normalization, BWF, profile and edge options work the same way as they do before the mixer.

The commands support standard mono and stereo tracks saved in Ardour format 7003 with pre-fader disk playback. Supported panner modes include the stock mono panner, balance, stereo panning with width and static panner bypass. Trim and fader automation support Play mode in AudioTime. All panner automation lists must agree on Play mode. An empty curve in Play mode uses the stock default of 1 for trim and fader gain, 0.5 for pan position and 0 for width.

If the signal path contains a plugin, a send, unrecognized routing or automation that the renderer cannot reproduce, the command stops and explains why. For example, the Nika track (**Ника**) in Studio uses LV2. To hear the full mix, export from the editor. To hear Nika’s regions before the mixer, use `--render-playlist` explicitly.

Each range starts with a fresh transport locate. Gain smoothing restarts at that point. A line rendered separately can therefore differ from the same line cut out of a full render. The standard block size for comparison with Ardour is 4,096 samples. Even for a short final block, the engine evaluates the entire curve for the block before taking the requested portion.

### If a Curved value goes out of range

Ardour’s older polynomial calculation can lose precision when automation points are close together but far from sample zero. If a calculated value falls outside the allowed range, the render stops without publishing an output file. Retry both analysis and rendering with `--local-spline`. This option evaluates Curved segments using local coordinates between track automation points. Other interpolation modes and individual region envelopes stay unchanged. The result can differ from Ardour’s, so specify the option in both commands. The report records it in `local_spline`.

See the [Ardour comparison report](../../doc/lab/lanes/strip-render.md) for test details and known limitations.

## Bus or master mix

The output of `--list-playlists` includes a `buses` array. Choose the `id` of the bus you want. The `master` field identifies the master bus. Its ID in the Base tutorial session is 26.

~~~sh
session=local/GPUI/examples/Base/Base.ardour
./run.sh --gpui --analyze-mix "$session" 26 --range 5 72005 --profile master.jsonl
./run.sh --gpui --render-mix "$session" 26 --out master.wav --range 5 72005 --bwf
~~~

The analysis report includes `point=mix` and `bus`. Rendering and analysis accept the same options as for a single track. When you select an intermediate bus, the signal comes from its main outputs before the next stage. The default end point is the end of the last region across all connected tracks.

The renderer follows saved main audio port connections. It supports multiple sources feeding one input, signals split across buses, cascaded buses, mono and stereo. It processes each route’s gain and panning once per block, even when the signal follows several paths.

Use the editor’s regular export for signal paths involving plugins, sends, external bus inputs or latency compensation. The separate `mastervolume` control must be at unity because its effect depends on the Ardour profile. Automation of the regular master fader is supported. If the signal path contains an ambiguous connection, a cycle or an unsupported processor, the command reports an error and leaves no finished file.

## Timestamp, bit depth and dither

```sh
./run.sh --gpui --render-playlist "$session" 213 --out line.wav \
    --range 108000 172800 --format s24 --bwf --tpdf-seed 127
```

- `--bwf` writes the first sample’s position to `TimeReference`. In this example the timestamp is 108000 at 48 kHz. Zero is also valid. Positions are measured from timeline zero, with no SMPTE offset or time of day added.
- `--format f32` preserves Float32 values, including those above 0 dBFS. With `s16` or `s24`, a sample with an absolute value above unity stops the render before the file is published. The final status line reports how many samples were clamped when rounding values near the limits.
- For integer output, you can add triangular dither. Reuse the same `--tpdf-seed` value for reproducible results. Omitting the option adds no noise. The renderer switches to RF64 automatically if the file exceeds RIFF capacity. See the [format and limit checks](../../doc/lab/lanes/media-writer-03.md).

For interchange with other editors, specify `--container` and a matching extension.

| Option | Output | Limits |
| --- | --- | --- |
| `wav` | `.wav` | Default. Supports `--bwf` and RF64 |
| `aiff` | `.aiff` or `.aif` for `s16` and `s24`, `.aifc` for `f32` | Container limits the total size to about 4 GiB |
| `caf` | `.caf` | LPCM only |
| `w64` | `.w64` | Wave64 |

For each container, the renderer checks the header, file length and alignment before making the file available. The `--bwf` option works only with `wav`.

## Prepare listening copies

First save an uncompressed WAV. Choose integer PCM if the set will include FLAC. The following example creates four versions of one track in a new directory and checks their durations.

```sh
./run.sh --gpui --render-playlist "$session" 213 --out full-track.wav --format s24
./run.sh --gpui --encode-set full-track.wav --out preview --formats flac,opus,mp3,vorbis --quality high
```

You can also supply a WAV from another editor. This command runs on Linux and requires local copies of `/usr/bin/ffmpeg` and `/usr/bin/ffprobe`, a file system that supports atomic rename without replacement, `openat2` support and access to `/proc/self/fd`. Choose a directory accessible only to trusted users.

- Supply one regular RIFF WAV file up to 2 GiB, mono or stereo, at 44.1 or 48 kHz, in PCM16 or PCM24. Lossy formats also accept Float32 in the range −1 to +1. Keep the original file to archive the BWF timestamp.
- List the formats separated by commas without spaces. The `compact`, `standard` (default) and `high` profiles determine the codec settings. FLAC always undergoes a decoded sample check. Opus is decoded at 48 kHz.
- The new directory contains your choice of `render.flac`, `render.opus`, `render.mp3` and `render.ogg`, plus `report.tsv`. The command also prints a JSON report. If you see `directory_synced: false`, the directory exists but the system has not confirmed that the directory entry reached disk.
- The entire set is rejected if the directory already exists, a codec is unavailable or decoding changes the length of a short line. For very short clips, try FLAC alone. See the [validation criteria and results](../../doc/lab/lanes/media-delivery-03.md).

## Compare two takes in the editor

Stop the transport, select two audio regions with the same channel count and open **Loudness analysis…** (**Анализ громкости…**). You can also specify two separate ranges. Use the arrow keys to switch tabs. After changing the gain, return focus to the report window and press **F5**. The comparison stays hidden until you refresh it.

For short lines where Ardour provides no integrated reading, the bundled host checks the same sample stream with the Rust meter. The label **LUFS-I · Radour** identifies this case. Measurement requires at least one full 400 ms window at a sufficient level. The meter distinguishes a clip that is too short, a pause and an actual reading of 0 LUFS. Native Ardour measurements take precedence.

In the Studio tutorial project, the first two regions on the Nika track (**Ника**) last 1.1 and 2.7 seconds. Before editing, their readings round to −32.40 and −33.44 LUFS-I. To match loudness for comparison, the report suggests lowering the first region by 1.04 dB. This leaves the regions’ levels in the session unchanged.

## Loudness normalization

```sh
./run.sh --gpui --render-playlist "$session" 213 --out checked.wav --normalize -23 --ceiling -1
```

For this example, the two values set a target of −23 LUFS-I and a ceiling of −1 dBTP. For a multichannel file, also specify the channel roles with `--layout`. The renderer applies **one gain factor** to the entire selection, preserving its internal dynamics. If reaching the target would exceed the peak ceiling, the result stays quieter.

The command returns JSON. The `normalization.plan` field lists the original measurements, target and gain factor. The `float_verification.outcome` field tells you whether the result came within 0.01 LU of the target (`target_met`), the peak ceiling limited the level (`peak_limited`), or the set of windows included in the loudness measurement changed (`gate_limited`). The `encoded` section contains measurements taken after reopening the file, including the effects of rounding and dither. Check `encoded_target_met` and `encoded_headroom_db`. The renderer does not publish the output file if the result exceeds the peak ceiling, the rounding error is too large or loudness cannot be measured. For very quiet passages, try Float32 first. Integrated loudness requires at least one full 400 ms window.

## Find where the audio starts and ends

Add `--edges` to the playlist analysis command. It suggests boundaries and leaves the source material and edit points unchanged.

```sh
./run.sh --gpui --analyze-playlist "$session" 213 --range 108000 172800 --edges voice
./run.sh --gpui --analyze-playlist "$session" 213 --range 108000 172800 --edges voice --threshold-dbfs -76
```

- `strict` finds the first and last samples that exceed −90 dBFS in at least one channel. A threshold of `-320` includes every nonzero sample.
- `voice` defaults to −60 dBFS. It requires a total of 1 ms above the threshold and allows gaps of up to 3 ms. It keeps up to 20 ms of available audio before the detected signal and up to 250 ms of available tail. It can miss a whisper or mistake several clicks for speech. Listen to both ends and lower the threshold if needed.
- `edges.signal_range` and `edges.keep_range` give absolute boundaries for `--range` in session samples, with the end point excluded. The nested `edges.report` gives sample positions relative to the start of the analyzed range and the settings actually used. The `plan.tail_missing` field shows how many tail samples could not be included. If no signal is confirmed, both ranges and the plan are empty.
- Internal pauses are preserved. Levels and the profile always cover the full requested range. See the [checks against AudioGrapher and quiet passages](../../doc/lab/lanes/edges-03.md).

## Locate a level jump

```sh
./run.sh --gpui --analyze-playlist "$session" 213 --range 108000 172800 --profile line.jsonl
```

The JSON summary still goes to stdout. Its `profile` field gives the number of intervals, the overall peak and its position. Choose a **new** JSONL file. Each line covers a 100 ms interval measured from the start of the selected range. The last interval can be shorter (`partial`). The interval `[start, end)` and `peak_frame` use session samples. Channel numbering in `peak_channel` starts at zero. If peaks tie, the earliest sample wins, then the first channel.

To find overloads, sort the intervals by `sample_peak_dbfs`. The `full_scale_samples` field counts individual samples across all channels with an absolute value at or above unity. It shows where the signal reached or exceeded full scale. It does not establish whether distortion occurred. For intersample peaks, check `levels.true_peak_dbtp` in the summary. The `momentary_lufs` and `short_term_lufs` readings cover 400 ms and 3 s windows respectively, ending at the interval’s right boundary. A value of `null` means the level was unmeasurable or the window was incomplete.

## Measure loudness and compare takes

Use `--list-playlists` to choose a track. Each track has its own list of regions. The example uses two clips from the Nika track (**Ника**) in the tutorial session. The `--fps` option converts the duration difference to video frames. Supply the frame rate of your edit, such as `60` or `24000/1001`.

```sh
session=local/GPUI/examples/Studio/Studio.ardour
./run.sh --gpui --list-takes "$session" 213
./run.sh --gpui --analyze-playlist "$session" 213 --range 108000 172800
./run.sh --gpui --compare-takes "$session" 801 802 --fps 60 --ceiling -1
./run.sh --gpui --compare-takes "$session" 801 802 --fps 60 --ceiling -1 --out pair.wav
```

**Analysis** reads the active playlist with overlaps and returns JSON measurements including LUFS-I, short-term and momentary loudness, LRA, sample peak and true peak. Silence and incomplete windows can yield `null`. For more than two channels, specify the roles in actual channel order, for example `--layout F,F,F,LFE,S,S`. F means front, S means surround and LFE means low-frequency effects. A standard mono signal counts once.

**Comparison** reads two regions by ID, each in isolation from the other and from neighboring regions. It includes muted takes. Each region retains its original fades, envelope, gain, polarity and duration. Both recordings must have the same channel count, either mono or stereo. The comparison matches integrated loudness by attenuation. The optional `--ceiling` setting, from −60 to 0 dBTP, can apply additional attenuation to both takes. No compression or time stretching is applied.

- `plan.delta_samples`, `delta_ms` and `delta_video_frames` give the difference in duration, B minus A. A difference of +42 at 60 frames per second means the second clip is 700 ms longer. This compares the full region lengths, including pauses.
- `verification.residual_lu` gives the loudness difference, B minus A, **after** applying the gain factors and measuring again. The difference may still be audible if attenuation pushed part of the signal below the meter’s gate. Check by ear. See the [reference measurements](../../doc/lab/lanes/loudness-03.md).
- Without `--out`, the command returns only the report. With `--out`, it writes a new WAV containing A, half a second of silence, then B. The `audition.start_b` field gives the sample where B starts. Levels are measured separately. If either take lacks measurable integrated loudness, the command exits without creating a WAV. Save a longer clip or listen to the originals without loudness matching.
- To compare both takes through the same processing chain, import the resulting WAV onto a separate track. A compressor or reverb may carry state from one clip to the next. Automatic switching between takes within a single live channel is not yet available here.

## What the playlist render includes

- The render accounts for the selected source channels and their gain, the offset into each source, region polarity and gain, muted regions, Ardour’s manual layer order, transparency, fades and their inverse curves, and the region envelope.
- The playlist signal comes from before the mixer. Track mute and solo, processors, the fader and its automation, panning, monitoring, sends, buses and the master do not affect it. For final mix delivery, export from the working session.
- The renderer supports session format 7003, local files in interchange, audio region boundaries on whole samples and a superclock timebase with an integer number of ticks per sample. Supported containers are WAV/BWF/RF64, AIFF/AIFC, CAF LPCM and Wave64 with [supported PCM encodings](../../doc/lab/lanes/media-formats-03.md). Unix also supports [local FLAC files](../../doc/lab/lanes/media-flac-03.md) with a known length, 16 or 24 bits and 1–8 channels. All regions must have the same channel count. Channels come from the original regions. If no fade shape is specified, the renderer uses the factory default 64-sample constant-power fade. It does not import settings from the user’s Ardour profile.
- Choose playlists without region effects or compound sources. External directories, nonstandard envelopes, unknown region structures, some older serialization formats and very short regions can cause the command to fail. Session model reader limits also apply, including those affecting other tracks. XML size is limited to 128 MiB. Snapshots over 64 MiB can contain up to 2,097,152 `<` characters and 4,194,304 `=` characters, including those in comments and field contents. The maximum length of a single range is 4,294,967,295 audio frames. Check free disk space before a long render. Use the original editor for other formats.
- The calculation follows Ardour’s read pattern of 4,096-sample blocks starting at the requested position. The final block may be shorter. With envelopes, rendering a range separately can produce a different result from cutting the same range out of a longer WAV. See the [analysis and tests](../../doc/lab/lanes/automation-vectors.md).

This standalone feature is part of the migration to Rust. The full mixer, recording and plugin processing still use the Ardour engine.
