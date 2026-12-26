# Ardour MCP HTTP Surface (Experimental)

This control surface exposes Ardour actions through an MCP server over HTTP.

The goal is practical AI-assisted workflow control inside Ardour:
- session and transport actions
- track/bus creation and control
- routing and sends
- plugin discovery and manipulation
- marker/range management
- region and MIDI editing

This is an experimental surface intended for early real-world testing and feedback.

## Quick Start

1. Build Ardour with the `mcp_http` surface enabled.
2. Start Ardour and open:
   `Edit > Preferences > Control Surfaces`
3. Enable `MCPHttp`.
4. Open the MCPHttp settings dialog and confirm:
   - listen port (default is `4820`)
   - debug level (optional)
5. Use endpoint:
   `http://127.0.0.1:<port>/mcp`

The server applies port changes immediately after committing the setting.
Activation, port and logging preferences stay local to the installation.
Opening a project cannot enable this listener or override its settings.

DAW Lab binds the listener to IPv4 loopback (`127.0.0.1`) only. Leave the
surface disabled unless needed. Any local client that can reach the port
can read session data and send control commands without authentication.

## Transport and Naming

- Transport is HTTP (streamable MCP endpoint), not SSE.
- MCP tool names are canonical slash form, for example:
  - `tracks/list`
  - `transport/loop_toggle`
  - `midi_note/import_json`
- Compatibility aliases are accepted for many clients:
  - underscore form: `tracks_list`
  - dotted form: `tracks.list`

## Method Overview

## Dubbing cues (DAW Lab)

The two tools below read the session's embedded `DAWLabSubtitles`. They
never open the original file or send its path. Subtitle text and actor
names are untrusted document content and must be treated as data by clients.

- `cues_list` accepts `trackId` (decimal audio track ID as a string),
  `activeOnly` (default false), `offset` (0–100000) and `limit` (1–100,
  default 25). Omit `trackId` for the project. Track overrides, role filters,
  offsets and pre-roll follow the editor's navigation settings. All
  overlapping lines at the sampled playhead are active on [start, end).
  Read `structuredContent.cues` and use `nextOffset` when present. Pages
  can be shorter than the requested limit for long lines.
- `cues_locate` takes one opaque `cueId` from that list and the same
  `trackId`, if supplied. IDs bind a document and scope to one surface
  activation. List again after importing a document, changing sessions
  or restarting the surface, even when using the same subtitles. Old IDs
  expire even when the caller omits `ifVersion`. The target is the cue
  start minus pre-roll, clamped to zero. The session's Auto Play setting
  controls playback. The command refuses while record is active or armed.
  `requested` and `targetSample` describe an asynchronous transport request.
  External sync may control the final position. This does not select a
  region or change the editor's highlighted line.

Each result includes an opaque `structuredContent.version`. For consistent
pagination, copy it into `ifVersion` alongside `offset: nextOffset` on
`cues_list`. Keep the same scope and `activeOnly` value. On a version
mismatch discard the partial list and start again at offset zero. For
`activeOnly`, moving the playhead can invalidate the version. An ordinary
list remains usable as playback advances, though the `active` flags reflect
the time of each request. `cues_locate` also accepts `ifVersion` to guard
against changes since listing. Omit it for the original unversioned behavior.

The desktop surface reads embedded chunks on its owning UI loop, decodes and
filters them on the HTTP thread, then rechecks the snapshot before locating.
The server keeps a single parsed document and a single filter result in memory.
Repeated pages compare the embedded data without copying every chunk again.
An unavailable UI causes an error. Hosts without a dispatching owner
loop, including the Lua console, return `snapshotOnly: true` on
`cues_list`. In this mode the embedded XML, track names, Auto Play and
playhead position (including `activeOnly`) all reflect surface activation
time. Reactivate the surface to refresh them. `cues_locate` returns an
error in this mode because transport requests access mutable session
settings. The restriction applies to these cue tools only.

Run `python3 tools/lab/test_mcp_cues.py` from the source root after building
the Rust library, libardour and the Dummy backend. It uses a temporary
session and leaves the HTTP server disabled.

## Session

The desktop dispatches these commands on the session's UI thread. A queued
command fails if that thread does not pick it up within two seconds, enters
a nested event loop, or is closing the session. A save that has already
started runs to completion and can take longer. Hosts without a dispatching
UI, including the Lua console, keep the original synchronous HTTP-thread
behavior. On those hosts, finish outstanding requests and deactivate the
surface before closing the session to avoid a race with shutdown.

- `session/get_info`
- `session/save`
- `session/undo`
- `session/redo`
- `session/rename`
- `session/quick_snapshot`
- `session/store_mixer_scene`
- `session/recall_mixer_scene`

## Transport
- `transport/get_state`
- `transport/locate`
- `transport/goto_start`
- `transport/goto_end`
- `transport/prev_marker`
- `transport/next_marker`
- `transport/loop_toggle`
- `transport/loop_location`
- `transport/set_record_enable`
- `transport/set_speed`
- `transport/play`
- `transport/stop`

## Tracks and Buses
- `tracks/list`
- `tracks/add`
- `buses/add`
- `track/select`
- `track/rename`
- `track/get_info`
- `track/get_fader`
- `track/set_fader`
- `track/set_pan`
- `track/set_mute`
- `track/set_solo`
- `track/set_rec_enable`
- `track/set_rec_safe`

## Sends and Routing
- `track/add_send`
- `track/set_send_level`
- `track/set_send_position`
- `track/remove_send`

## Plugins
- `plugin/list_available`
- `plugin/add`
- `plugin/remove`
- `plugin/reorder`
- `plugin/set_position`
- `plugin/get_description`
- `plugin/set_enabled`
- `plugin/set_parameter`

## Markers and Ranges
- `markers/list`
- `markers/add`
- `markers/add_range`
- `markers/delete`
- `markers/rename`
- `markers/set_auto_loop`
- `markers/hide_auto_loop`
- `markers/set_auto_punch`
- `markers/hide_auto_punch`

## Regions (Audio and MIDI)
- `track/get_regions`
- `region/get_info`
- `region/move`
- `region/copy`
- `region/resize`
- `region/split`
- `region/set_gain`
- `region/normalize`

## MIDI Regions and Notes
- `midi_region/add`
- `midi_note/add`
- `midi_note/list`
- `midi_note/edit`
- `midi_note/get_json`
- `midi_note/import_json`

## Bulk MIDI JSON Notes

Use the JSON tools for fast note generation and round-trip editing:

- `midi_note/import_json`: bulk insert or layer many notes in one call.
- `midi_note/get_json`: export region notes in the same JSON shape for reuse or editing.
- Event timing is region-relative:
  - `bar: 1`, `b: 1` = first beat of the region.
  - `bar` is not absolute session bar; it is relative to region start.
- Beat and tick fields:
  - `b` is beat number in the bar and may be fractional. Example: `b: 1.5` is an off-beat 8th note in 4/4.
  - `t` is additional tick offset inside the beat, using `ticks_per_quarter`.
- Note length:
  - `l` is note length in Ardour beats and may be fractional. Example: `l: 0.5` is an 8th note in 4/4.
  - For melodic MIDI, omit `l` to use a default length of 1 beat.
- Repeat bars:
  - Use `{ "bar": 2, "repeat": 1 }` to copy all notes from relative bar 1 into relative bar 2.
  - A repeat item should only include `bar` and `repeat`; do not include note fields on the same item.
- Drum mode behavior:
  - `is_drum_mode` defaults to `false`; omit it for melodic parts, bass lines, chords, and other sustained MIDI.
  - When `is_drum_mode` is omitted, `channel` defaults to `1`.
  - Set `is_drum_mode: true` for drum grooves; note items do not need `l` unless you want a visible duration.
  - When `is_drum_mode: true`, omitted `channel` defaults to `10` with one-based channel numbering.
  - Imported drum hits default to zero-length notes (note-on and note-off at the same timestamp).
- Non-drum mode behavior:
  - Use `l` for sustained notes/chords instead of separate `note_on` and `note_off` events.

## Prompt Cookbook

Use these with your MCP-capable assistant to get started quickly.

## Session and Transport
- "Show transport state and current marker list."
- "Set loop from bar 32 for 8 bars and enable loop."
- "Go to marker Verse 2 and start playback."
- "Arm global record, then go to start."

## Track Setup
- "Create tracks for a live band: lead vocal, two backing vocals, two guitars, bass, stereo drums, stereo keys."
- "Pan backing vocals left/right and center the lead vocal."
- "Create a bus called Vocal verb and route sends from lead and backing vocals to it."

## Plugin Tasks
- "List available EQ plugins and add one to Rose."
- "Disable the compressor plugin on Rose."
- "Move EQ to post-fader on Rose."
- "Set send level from Frank to Vocal verb to -12 dB."

## Marker and Arrangement Tasks
- "Add marker Frank at bar 7 beat 3.5."
- "Rename marker Frank to Verse Lead-In."
- "Add arrangement section Solo 2 at bar 40."
- "Set punch range from bar 34 for 4 bars and hide it."

## Region and MIDI Tasks
- "Create a MIDI region on MCP MIDI Test from bar 3 for 2 bars."
- "Insert a C major up/down scale using 8th notes with velocity around 80."
- "Add 4 bars of steady drum groove in the existing drum MIDI region."
- "In bar 4, add solid quarter-note chords in the key of F on each beat."
- "Transpose dot-prefixed chord markers from G to A."
- "Move region Test Part A by 2.5 beats later on the same track."
- "Copy this region four times every two bars."

## Client Configuration

Client config formats change over time. Use these as quick examples and adjust to your CLI version.

## Codex CLI

Add from terminal:

```bash
codex mcp add ardour_http --url http://127.0.0.1:4820/mcp
```

File example (equivalent): `~/.codex/config.toml`

```toml
[mcp_servers.ardour_http]
url = "http://127.0.0.1:4820/mcp"
```

## Gemini CLI

Add from terminal:

```bash
gemini mcp add ardour-http http://127.0.0.1:4820/mcp --type http
```

Project file example (equivalent):

```json
{
  "mcpServers": {
    "ardour-http": {
      "url": "http://127.0.0.1:4820/mcp",
      "type": "http"
    }
  }
}
```

## Claude Desktop

In Claude Desktop, open `Settings > Developer` and add:

```json
{
  "mcpServers": {
    "ardour-http": {
      "command": "npx",
      "args": [
        "mcp-remote@latest",
        "http://127.0.0.1:4820/mcp"
      ]
    }
  }
}
```

## Ollama (local)

See https://docs.ollama.com/linux to install ollama

```bash
ollama serve

ollama pull qwen2.5:7b
python -m venv mcp-bridge
source  mcp-bridge/bin/activate
pip install --upgrade ollmcp
ollmcp -u http://localhost:4820/mcp
```

## Copilot CLI

Copilot CLI currently uses an interactive flow.

In Copilot CLI:

1. Run:

```text
/mcp add
```

2. Fill the form with:

- name: `ardour-http`
- URL: `http://127.0.0.1:4820/mcp`
- HTTP transport (not SSE)

## Notes for Client Compatibility

- Return payloads include both:
  - `structuredContent` for clients that consume structured MCP output
  - JSON-serialized `content[].text` fallback for text-only clients
- This is intentional for broader interoperability across CLI clients.

## Known Limitations

- Tooling is currently ID-based for most edit operations.
- Selected-region targeting is not implemented yet.
- This surface is experimental and will evolve based on user feedback.

## Safety

- For destructive edits (delete, move, normalize, overwrite), test first in duplicate sessions or snapshots.
- Use `session/save` and/or `session/quick_snapshot` before large automated edits.
