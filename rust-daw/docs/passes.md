# Loop takes and track group recovery

**English** · [Русский](passes.ru.md) <!-- languages -->

If Radour's Rust recorder saved several loop passes in a single BWF file,
you can inspect the boundaries of each take and extract the takes as
separate WAV files. Radour checks the audio and the `rdtk` table. You
can do this without opening a project or a graphical window, starting
an audio server, or connecting an audio device.

If you were recording several tracks at once and found a hidden
`.radour-group-*` directory, see [Recover a track group](#recover-a-track-group).
Both operations run locally.

## Inspect and split a recording

From the installation directory containing `run.sh`, specify the path to
the finished recording. For `--out`, choose a new name in an existing
directory.

```sh
./run.sh --gpui --list-passes "Вокал.wav"
./run.sh --gpui --split-passes "Вокал.wav" --out "Дубли вокала"
```

From the GPUI bundle directory, start the commands with `./start.sh`.
From the source tree, use `rust-daw/dev.sh run --locked -p daw-lab --bin daw-lab --`
followed by the same arguments that come after `--gpui` above.

Listing passes reads the entire file and returns JSON. Use `split_bytes`
to estimate how much space the output will need. The new directory will
contain `pass-0001.wav`, `pass-0002.wav`, and subsequent takes in recording
order. Each file retains the sample rate, channel order, and Float32
sample values without resampling or normalization. The output format is
BWF, using RF64 when necessary. If the last take is incomplete, it ends
where recording stopped, with no added silence.

To line up takes across tracks, use the BWF timestamp on import. Every
pass starts at the first punch-in position. The extracted files exclude
the pre-roll and the gaps between punch windows. Keep the original BWF
if you need the positions in the continuous input stream and the pass
table. The individual files do not contain the table.

## After an interruption

If you find a hidden `.radour-*.partial` file, wait for the writer to
close it and select **one** incomplete recording. Replace the filename
in the example with the actual name.

```sh
./run.sh --gpui --recover-passes ".radour-ABC123.partial" --out "Возвращённые.wav"
./run.sh --gpui --list-passes "Возвращённые.wav"
./run.sh --gpui --split-passes "Возвращённые.wav" --out "Возвращённые дубли"
```

The `.partial` suffix is reserved for recovery. Even if the file has a
valid header after a crash, recover it under a new name without that
suffix before listing or splitting passes.

The command writes a separate BWF containing all complete frames up to
the last verified checkpoint. If the latest checkpoint is corrupt, the
command falls back to the previous valid one. Recovery fails if there
is no valid checkpoint. Audio beyond the verified boundary remains
only in the original file. Check the duration and the last take before
continuing. For Ardour session journals, use the separate
`--recover-take` command.

## Recover a track group

If a group recording was interrupted, wait for the writer to stop.
Look for a hidden `.radour-group-*` directory next to the intended
destination. Recovery requires the **entire directory**, including
version 2 of `plan.json` and one audio file. You can work on a separate
copy of the directory. Keep the filenames inside it unchanged.

Inspect the contents first. Substitute your directory name below.

```sh
./run.sh --gpui --list-group ".radour-group-Xy1234"
```

The command returns JSON. Check `state` to decide what to do next.

| `state` | What Radour found | Next step |
| --- | --- | --- |
| `pending` | All tracks are available up to the last valid checkpoint in the `.partial` file | Check `frames` and `end`. Recovery may omit the end of the recording |
| `ready` | A complete `capture.wav` remains after a failed attempt to publish the output directory | Retry saving the tracks to a new directory |
| `published` | A verified set of individual BWF files with a `manifest.json` | Inspect or import the files. No further recovery is needed for this set |

For `pending` or `ready`, choose a new name **outside the source directory**.
Then check the result with the same listing command.

```sh
./run.sh --gpui --recover-group ".radour-group-Xy1234" --out "Спасённая запись"
./run.sh --gpui --list-group "Спасённая запись"
```

Each armed track gets a separate BWF file with its own channel order.
The numbering reserves positions for unarmed and record-safe tracks,
so `track-0003.wav` may follow `track-0001.wav`. The tracks stay
sample-aligned. Recovery adds no silence and leaves the session unchanged.
The new directory appears only after every track passes verification.
If the destination already exists or any track fails to save, the source
remains available for another attempt. Check the free space and choose
a different unused name before retrying. You cannot recover a recording
from the intermediate files in `.radour-tracks-*` directories.

| Group field | Meaning |
| --- | --- |
| `status`, `input`, `output` | `listed` or `recovered`, the source path, and the output path. When listing a group, `output` is `null` |
| `recovered`, `partial` | Whether the directory was recovered and whether recovery used only the verified portion of the recording. The output manifest retains both flags |
| `time_reference`, `end`, `frames`, `rate` | First frame, exclusive end position, frame count, and sample rate in Hz |
| `requested_end` | Planned end position from the recovery journal. This is `null` for a manual stop or when there is no such journal |
| `ignored_bytes` | Bytes on disk beyond the verified portion that remain only in the source. A zero value cannot rule out the loss of data that never reached disk |
| `inputs`, `channels` | Number of physical inputs and total number of recorded channels, counting reused inputs each time |
| `tracks`, `files` | All tracks with their IDs, zero-based input numbers, and `armed` and `record_safe` flags. Filenames cover only armed tracks, in the same order |
| `output_bytes` | Combined size of the output BWF files, including headers and excluding the manifest and filesystem overhead |

The commands fail if recording is active, a checksum is invalid, the plan
has been replaced, or the directory contains multiple source files.
Older experimental recordings with a version 1 plan lack a link between
the plan and the audio. In that case, use the combined `capture.wav` or
explicitly recover the multichannel `.partial` file with `--recover-passes`.
You will need to verify the channel assignments separately. The link between
the routing plan and the audio, along with the checksums, helps detect
corruption.
Use trusted local directories.

Groups have separate limits of 64 GiB for all input audio files combined
and 64 GiB for all output audio files combined. Metadata is limited to
256 KiB per file. Radour prepares the results in a private
`.radour-tracks-*` directory. Publishing the results requires an atomic
rename within the same filesystem, with a guarantee that the operation
will never replace an existing destination.
Radour keeps the original audio and plan even after successful recovery.

## JSON fields for loop passes

On success, the command writes one line of JSON to standard output.
On failure, check the exit code and the message on standard error.
If report output was interrupted, check whether the result already
exists before retrying.

| Field | Meaning |
| --- | --- |
| `status` | `listed` for inspection, `split` for an extracted directory, or `recovered` for a recovered BWF |
| `input`, `output` | Paths exactly as supplied to the command. When listing passes, `output` is `null` |
| `rate`, `channels` | Sample rate in Hz and number of physical channels |
| `frames`, `pass_count` | Number of frames in the recording and number of nonempty passes |
| `time_reference` | BWF timestamp in frames, including the high 32-bit word |
| `split_bytes` | Combined size of the individual files, including all headers and excluding filesystem overhead |
| `punch` | The `start` and `end` positions and the `repeat_every` interval. Unspecified values are `null` |
| `passes` | Array of passes from first to last |

Each pass has a zero-based `index`, an extraction filename `file`, a length
in `frames`, a BWF timestamp `time_reference`, and a `partial` flag for
an incomplete punch window. Only the split command creates these files.
Each of the three ranges is an object with an inclusive `start` and an
exclusive `end`. All positions are in frames at the original sample rate.
For long recordings, parse integers with at least 64 bits of precision.

- `source` gives the range within the combined BWF, measured from frame zero of the file.
- `input` gives absolute input positions, including all preceding loop iterations and gaps.
- `timeline` gives session positions after the transport returns to the loop start.

Paths are usually strings. If the path bytes are invalid UTF-8, the JSON
contains an object with the original Unix bytes, such as
`{"bytes":[97,255]}`. Prefix a relative path that starts with two hyphens
with `./`.

## Requirements and limits for loop passes

- The limits are 1,024 passes and 64 GiB of input data. The combined size
  of all output files is also limited to 64 GiB. Radour never truncates
  passes to meet the limit.
- You need a regular local file with a Radour pass table. An arbitrary WAV
  file does not identify pass boundaries. Keep the input file and parent
  directories unchanged during the operation. Neither the input file nor
  the destination may be a symbolic link.
- Radour never replaces existing output files or directories. It verifies
  all extracted files in a temporary `.radour-passes-*` directory next to
  the destination, then publishes the finished directory in a single
  rename. If the filesystem cannot rename atomically without replacing
  an existing destination, the operation fails. Recovery uses a separate
  temporary `.radour-*.partial` file.
- The source and session playlist remain unchanged. To undo extraction,
  verify that the project does not use the copies, then delete only those
  copies. The commands run locally from the CLI on Unix systems with
  64-bit atomic operations. Testing was performed on Linux.
- The [recording notes](../../doc/lab/lanes/takes-03.md) describe the
  format, a synthetic signal example, and the test conditions.
