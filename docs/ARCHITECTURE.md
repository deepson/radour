# Radour 0.2 architecture

**English** · [Русский](ARCHITECTURE.ru.md) <!-- languages -->

In live mode, the GPUI window and the audio engine run in separate processes. This lets us test Radour on real Ardour sessions as we port features to Rust.

```text
GPUI  ─┐
Lua   ─┼─► daw-lab (Rust) ──► dawlab-engine (C++) ──► libardour ──► JACK
MCP   ─┘         │                   │                              PipeWire JACK
                 └─► daw-video       ├─► session, recording, MIDI, graph, export
                     FilmCraft       └─► plugins and editor processes
```

| Component | Entry points and responsibilities |
| --- | --- |
| Startup | [run.sh](../run.sh) and the [CLI](../rust-daw/crates/desktop/src/main.rs) select the mode, example set and working copy. |
| GPUI client | [Live editor](../rust-daw/crates/desktop/src/ardour/live/) and [window layout](../rust-daw/crates/desktop/src/ardour/live/view/shell.rs). The client handles focus, gestures, timeline layout and themes, and displays snapshots of engine state. |
| Control | [daw-control](../rust-daw/crates/control/src/lib.rs) provides command catalogs and validation for Lua and MCP. The demo project and the live host support different sets of commands. |
| Host | [engine.cc](../tools/lab/engine/engine.cc) and its [modules](../tools/lab/engine/AGENTS.md) negotiate the protocol, manage the working copy, check state and call libardour. |
| Audio | [libardour](../libs/ardour/AGENTS.md) manages the live processing graph and disk I/O. The [audio crate](../rust-daw/crates/audio/) supports standalone Rust mode, media processing and experimental implementations. |
| Subtitles and video | [daw-cues](../rust-daw/crates/cues/), [daw-video](../rust-daw/crates/film/) and the [video documentation](../rust-daw/docs/video.md). The interface between the client and the video process maps audio sample positions to frame times. |
| Plugins | [Octet](../rust-daw/crates/octet/), the [Windows host](../tools/lab/winhost/) and [its origins](../tools/lab/winhost/ORIGIN). We check the editor window and the DSP execution environment separately. |
| GTK client | [gtk2_ardour](../gtk2_ardour/) contains the original interface with changes from this fork. It has a separate build process. |
| Research | [collab](../rust-daw/crates/collab/) and [browser](../rust-daw/crates/browser/) are prototypes for future work. |

## Tracing and testing a command

1. Find the action in the [registry](../rust-daw/crates/control/src/lib.rs) and its handler in GPUI or the host. For example, `workspace.dialog` changes which window is visible without confirming any input. Check the state with `workspace.status`.
2. In live mode, keep the version, ID and permission checks in place. Record session edits in the engine’s undo history. Update the editor once the engine confirms the change. Never write files or wait for a UI response on the audio thread.
3. Test rejection of unsupported operations, Undo, reopening the session and issuing the same command again. If a change affects the sound, compare the PCM data and event timing against the baseline.
4. To compare GTK and GPUI, use separate copies of the same tutorial session. Match the device settings, effect versions and rendering mode.

The initial [architecture audit](../rust-daw/docs/architecture-audit.md) and [porting log](../rust-daw/docs/port.md) document the project’s history. See the [roadmap](../ROADMAP.md) for current goals.
