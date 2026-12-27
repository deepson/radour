# Collaborative projects

**English** · [Русский](collab.ru.md) <!-- languages -->

The [prerequisites for networking and requirements for an open server](self-hosting.md)
describe future work. You can currently test the model locally.

**Status as of December 17, 2026.** [daw-collab](../crates/collab/src/lib.rs)
models two or more local copies of a project. The tests exchange edits
between two participants in memory. There is no server, invitation system,
display of other participants' cursors in the editor, or network audio
transfer yet. You cannot open a shared session from the DAW menu.

The application still runs offline by default. Neither the Ardour engine
nor the desktop prototype depends on this library. The workspace excludes
it from `default-members`. The library adds no background threads, network
requests, or logging overhead to the standalone application. It uses only
Rust's `core` and `alloc`. A future network client could enable it through
a separate build feature.

## How edits merge

Suppose one participant moves a take to another track while a second
participant lowers its gain by 3 dB. The merged project plays the take
on the new track at the lower gain. If both participants move the same
take, one move wins in full. The model never combines the track from
one move with the position from the other.

1. Both copies use the same `ProjectId` and project sample rate. Positions
   are audio frame numbers at that rate. Each client that writes edits
   gets its own `ActorId`. Even two devices used by the same musician
   must have distinct IDs.
2. `Replica::create` assigns a permanent `ObjectId` based on the object's
   logical creation timestamp. Moving or renaming the object preserves its ID.
   When importing an existing project, assign each object an ID once
   and share the same mapping with all participants.
3. `Replica::edit` sets the absolute value of a single field. Fields
   include the label, track placement, reference to the original audio,
   gain, and removal flag. An edit that arrives before the creation
   operation stays in the log. `Replica::visible` hides the object until
   the creation operation arrives.
4. `Replica::apply` compares logical timestamps for each field of each
   object. The higher Lamport counter wins. If the counters are equal, the
   higher `ActorId` wins. The next local operation uses a counter greater
   than every value seen so far. Neither network speed nor the computer's
   system clock affects the comparison.
5. An exact duplicate has no effect. Reusing a timestamp with different
   content is a protocol error. `Replica::history` retains both valid
   concurrent edits. `Replica::get` returns the winning value. To restore
   the other value, a client can submit a new edit. A delayed rename
   cannot bring a deleted object back. Restoration requires a separate
   `Removed(false)` change.

Replicas converge when they receive the same set of valid operations
with unique timestamps. Before reusing an `ActorId`, replay the complete
log or resume the saved counter with its previous state. The model currently keeps
the entire log in memory. Long-running projects still need checkpoints,
bounded queues, and rules for pruning history once participants have
acknowledged the changes.

## Local transport controls and audio

[Presence](../crates/collab/src/presence.rs) keeps temporary participant
snapshots separate from the project. Each participant publishes a cursor
position and playback state. Moving your cursor does not move anyone
else's playhead. Snapshots have their own sequence numbers. The model
discards duplicate and older messages, even after a disconnect. When
reconnecting, continue the sequence or issue a new `ActorId`.

| Local action | Result |
| --- | --- |
| Follow a participant with `follow(Some(id))` | The client receives that participant's current playback position and whether playback is running. Subsequent changes are suggestions for the local transport. |
| Stop following with `follow(None)` | The other participant's cursor position remains available in the data. No new seek commands arrive. |
| Start local recording with `set_recording(true)` | Following stops and cannot resume during recording. After recording stops, choose whom to follow again. The `Playback` format has no commands to record, arm a track, or punch in automatically. |
| Offer a microphone | The participant publishes a `MonitorStream` ID. The input stays off until the listener explicitly calls `select_mic(Some(id))`. |
| Switch streams, withdraw an offer, or disconnect | The previous input selection is cleared. If the stream returns, the listener must select it again. Call `select_mic(None)` to turn the input off locally. |

For now, `MicInput` describes a future monitoring source. Device access,
audio transfer, latency compensation, and mixer routing still need to be
implemented. In the proposed workflow, the client records the original
take locally. Once recording stops, the client transfers the original
separately and verifies its hash, format, duration, and channel count.
Only an `OriginalPcm` reference goes into the project. `Change::Source`
cannot accept a monitoring stream ID in place of the original. If the
original is unavailable, the client must clearly identify the missing
media and prevent accidental export of the monitor stream.

## DAW integration

The [existing core](../crates/core/src/lib.rs) also defines `Frame` as
`u64`. Its `pcm_id` function computes a BLAKE3 hash of little-endian
`f32` samples. For mono audio, an adapter can decode the 64 hexadecimal
digits of `pcm_id` into the 32 bytes of `OriginalPcm.blake3`. Multichannel
exchange still requires agreement on channel order and reference test
vectors. The source and project sample rates are transmitted separately.
Label and gain limits match the checks in `Edit::valid` for `Gain`.

Version 1 of the `Project` format in `daw-lab-core` does not store stable
IDs for individual segments. Integration requires a migration, a mapping
between IDs and libardour objects, checks on object geometry and
relationships, error reporting in the UI, and an end-to-end test on a
copy of a session. The new log leaves the local `History` in place.
Undo in a shared project should check the current winning edit and submit
a separate compensating edit. Restoring an entire snapshot could undo
other participants' changes.

A future client must verify authorship, permissions, message sizes, and
timestamp validity before calling `apply`. The transport adapter must
recheck whether local recording is active immediately before applying a
deferred action. Iterate over collections, parse incoming data, and wait
for media outside the audio callback. Compiling the library for WebAssembly
alone provides neither a browser editor nor microphone access.

## How to run the checks

Run the following commands from `rust-daw` with the Cargo cache already
populated. The final command requires the `wasm32-unknown-unknown` target
to be installed.

    cargo test --locked --offline -p daw-collab
    cargo clippy --locked --offline -p daw-collab --all-targets -- -D warnings
    cargo build --locked --offline -p daw-collab --target wasm32-unknown-unknown

[Six tests](../crates/collab/tests/two_people.rs) cover independent edits,
two competing moves of the same region, deletion and restoration, project
identity errors, individual cursors with following, and independent
microphone selection. The conflicting moves test exercises all 120 delivery
orders of five operations. Each operation is sent twice. The test checks
the final placement, both histories, and the next local counter value.
