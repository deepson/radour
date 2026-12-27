# Controlling the entire DAW through Lua and MCP

**English** · [Русский](automation-api.ru.md) <!-- languages -->

## The prototype and the target architecture

The prototype shares a catalog of **16 commands** between Lua and local MCP. The control module guide describes the implemented interface in detail. The rest of this document outlines the target architecture. The move to Rust and GPUI should preserve programmatic access to editing, mixing and musical instruments, including mouse-free workflows. Support for arbitrary Ardour scripts, the full catalog of legacy MCP tools, transactions and audio buffer access each require separate work.

For each UI function, define an operation that code can invoke and a way to observe its result. For example, dragging the edge of a region translates to setting exact boundaries while preserving the alignment and gain curve. The precise mouse gesture is immaterial. The DAW is responsible for opening third-party plugin windows and editing the parameters plugins expose. A proprietary plugin’s internal buttons may be inaccessible through the host API. Any such limitations need separate agreement.

## What Ardour 9.8 already provides

The [source for the experimental MCP HTTP control surface](https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/surfaces/mcp_http/README.md) includes operations for tracks, buses, regions, plugins, MIDI and transport. The build [enables the module when libwebsockets is available](https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/surfaces/wscript#L63-L68). The [initialize and tools/list handler](https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/surfaces/mcp_http/mcp_http_server.cc#L8024-L8055) reports version 2025-03-26. In a hardware context, MCP can also mean Mackie Control Protocol. MIDI control surfaces are counted separately.

You can reproduce the [inventory](ardour-inventory.json) with a [script that uses only the Python standard library](../tools/ardour_inventory.py). Run the following commands from the root of the new project, pointing them at a complete Ardour 9.8 source tree.

```sh
python3 tools/ardour_inventory.py /path/to/ardour-src --check
python3 tools/ardour_inventory.py /path/to/ardour-src -o /tmp/ardour-inventory.json
```

The first command compares the results with the saved report without writing any files. The second creates a separate copy. With no options, the script updates the file alongside this document. It requires Python 3.9 or later. The reference revision is `22ed8656c2533e325322ff11831448e5123e0d4b`. The report includes a hash of the inputs read. For a source archive without Git metadata, the script restores source links if the hash of the known files matches exactly.

| Report section | Findings and how to use them |
|---|---|
| `mcp_tools` | [tools_json.inc](https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/surfaces/mcp_http/tools_json.inc) declares 95 names, including hello_world. After [canonicalization](https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/surfaces/mcp_http/mcp_http_server.cc#L150-L250), 69 names remain. The script found a dispatch branch for all 95. The report records field names, required fields, the schema hash and line numbers for the declaration, alias and handler branch. |
| `actions` | The GUI has 952 registration sites, 845 with a handler argument and 107 without one. The script identified 661 unique literal paths with handlers. At 159 sites it recovered a template with a variable context prefix. Another 21 names are computed at startup. The categories overlap. |
| `lua_bindings` | There are 2,584 named LuaBridge registrations, including classes, namespaces, fields and constants. These include 1,452 function registration sites with 1,443 distinct fully qualified names. The report retains repeated registrations in different environments. |
| `lua_config`, `lua_signals`, `editing_symbols` | The report lists 401 parameters across three sets of settings, 52 signals and 79 symbols from the editor’s list. A single parameter entry represents the generated getter, setter and property. Each symbol’s availability still needs verification in each environment. |
| `scripts` | The inventory covers 178 source files of six types, including 75 examples whose names start with an underscore. The [rules for shipping examples](https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/share/scripts/README) differ from the rules for running tests. |
| `mcp_candidates` | The 22 manually proposed mappings link DAW commands to their Lua and GUI sources. The `proposal_only` flag marks them as candidates for porting. Use `tools/list` to see which tools can actually run. |

Static analysis skips comments and disabled `#if 0` blocks, retains other conditional branches and flags computed names. It does not run Lua, resolve inherited methods, expand arbitrary macros or determine what the current selection makes available. Keep declared names, alias groups, callbacks and user-facing functions distinct. Dividing 16 by 95 or 952 cannot give a meaningful compatibility percentage.

Add a CI check against a running reference build. Build Ardour with the required options and export `tools/list`, [ArdourUI.actionlist()](https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/gtk2_ardour/luainstance.cc#L472-L505) and the available bindings in each mode. Match entries by ID and context, and track differences by platform. Each upstream removal, new name or schema hash change should trigger a review.

## A single path for state changes

```text
GPUI  ─┐
Lua   ─┼─► typed command ─► permission and version checks ─► plan and validate
MCP   ─┤                                                            │
MIDI  ─┘                                                            ▼
                                                     model owner and change history
                                                         │                 │
                                                 snapshot + events    prepare graph
                                                                           │
                                                               publish at block boundary
```

**The registry** receives descriptors from each module with the fields `id, version, input, output, required_scopes, availability, effects, undo, retry, owner, aliases, events`. Rust types are the source of truth for generating JSON Schema 2020-12, Lua annotations and help text. Check that each GPUI binding has a corresponding command or an explicit description of a purely visual gesture. Address parameters using stable IDs for the project, object generation, track, region, plugin instance and plugin parameter. Row indices, labels, disk paths and window focus are unsuitable as long-term keys.

**The model** has a single owner that applies changes in sequence. Readers receive an immutable snapshot with a revision number. Each command includes `project_id`, `expected_revision`, `operation_id` and arguments. Actions in a specific panel also include `view_id`. If a request refers to the current selection, the plan records the IDs of the selected entities. Recompute the plan if the selection changes before confirmation. Use separate versions for project state, transport state, transient meter readings and window layout.

**Time and units** must be explicit. Use integer sample positions in the project for audio. Musical time has its own representation with beats and a tempo map version. The [monitor specification](video.md) defines video timestamps. In new contracts, transmit integers outside JavaScript’s safe range as decimal strings with an explicit unit. Distinguish dB, linear gain, normalized position and the native parameter value. When importing a legacy `region_set_gain_db` call, set an absolute value. The prototype’s `region.gain` adds dB to the current level, so it cannot replace that call directly.

**Transactions** start by planning a group of edits on a copy of the state. Check permissions for every nested operation, validate ranges and port availability, look for routing cycles and assess the effects on caches and the need to rebuild the graph. Return a short diff with affected IDs, risks and an expiration time. At confirmation, verify the plan hash, user, revision and granted permissions. Commit the result as one history entry or reject the entire transaction. Device changes, starting a recording, external MIDI, exports and file deletion have separate lifecycles. Undo cannot be guaranteed to reverse them. Retrying with the same `operation_id` and arguments returns the original result. Reusing the ID with different arguments produces a conflict.

**Real-time processing** allows only preallocated structures and ready-to-use events with scheduled execution times in the audio callback. Keep parsing, IPC, control scripts in Lua, JSON, UI locks and plugin loading off the audio thread. Swap in the prepared graph at a block boundary and release the old graph outside the callback. Responses distinguish acceptance, scheduling, actual application and rejection. An overloaded queue returns `busy` and indicates whether the caller can retry. Coalesce level readings at a specified rate. Number structural changes sequentially and recover from gaps by reading a snapshot.

### Coverage by area

| Area | Required read and write access | Example of a verifiable outcome |
|---|---|---|
| Session and environment | Creation, opening, snapshots, state, recovery, templates, settings, devices, key bindings, workspaces and windows | A saved copy opens with the same graph and the original project remains intact |
| Transport and recording | Tempo, meter, synchronization, pre-roll, ranges, looping, punch, arming, safe stop and the take list | The recording event reports the actual boundary in samples |
| Editing and automation | Selection, playlists, sources, layers, comping, fades, time stretching, region gain and envelopes, automation points and write modes | Moving a region moves its envelope and leaves the track curve in place |
| Mixer and hardware | Tracks, buses, VCAs, groups, monitoring, scenes, sends, external JACK and PipeWire ports, channels and the connection matrix | After a port reconnects, reading the graph back yields the requested graph |
| Plugins | Catalog, creation, removal, groups, order, instance count, pins, sidechains, parameters, presets, bypass, cache and editor visibility | Parameter IDs survive renaming and pin changes update the right cache |
| Musical instruments | MIDI, MPE, notes, CC, programs, quantization, piano roll, patterns, clip launching, sample library and auditioning | A write and read cycle preserves beat positions, durations, channel and velocity |
| Video and text | Sources, frames, edit ranges, subtitle tracks, search, offsets, monitor and proxies | Seeking to a cue in variable-frame-rate video gives the same position as the GUI |
| Analysis and output | Measurements, clipping detection, export queues, stems, cancellation, reports, cache status and diagnostics | A render from a saved revision is comparable to a render started in the GUI |

## Preserving Lua scripts

The source tree uses [Lua 5.3.5](https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/lua/lua.cc#L38-L45). The prototype uses Lua 5.4. To check compatibility, consult the [binding reference](https://manual.ardour.org/lua-scripting/class_reference/), the [Ardour manual](https://manual.ardour.org/lua-scripting/) and the [Lua 5.4 compatibility notes](https://www.lua.org/manual/5.4/manual.html#8). Matching the language alone is insufficient to port the object model.

1. Work with copies of the original `.lua` files, slot settings, keyboard shortcuts and session. Write the migration output to a separate directory. Ardour stores [script state with the Lua version](https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/ardour/session_state.cc#L2183-L2201) and [uses factory bytecode](https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/gtk2_ardour/luainstance.cc#L1832-L1847). If the sources are missing, preserve the entry and offer recovery from the original environment. Never run imported project content automatically.
2. Extract metadata, entry points and API calls statically. Flag dynamic names for manual review. For each script, report one of four statuses together with the file and line number — “runs unchanged”, “adapter required”, “missing API” or “separate DSP host required”. Assign the first status only after verifying behavior.
3. Support a Lua 5.3 compatibility profile in a separate environment. The `Session`, `Editor`, `ARDOUR`, `Temporal`, `LuaDialog` and `LuaSignal` facades should use stable model references. Reproduce `:` method calls, `:iter()`, invalid object checks, enumerations, time conversions, parameter forms, atomic Undo and dialog cancellation behavior. For `Editor:access_action`, maintain a table of verified mappings with context and permissions. If an object has been deleted, return a consistent error so that its old index cannot accidentally refer to a new object.
4. Use disposable projects to compare before-and-after state in Ardour and the new DAW, including side effects, history and errors. Once the user accepts the migration, save the bindings and granted permissions with the code hash. Code updates require a permission review.

| Source type | Count | Critical behavior to preserve |
|---|---:|---|
| EditorAction | 68 | Parameters, factory, action, button, icon, editor focus and a single undo step |
| EditorHook | 10 | [Signal list](https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/gtk2_ardour/luasignal_syms.inc.h), ordering, unsubscription on session change and protection against feedback loops |
| SessionInit | 2 | One-time initialization of a new project and explicit confirmation before running again |
| Snippet | 44 | Interactive console, output, command history, available objects and explicit execution |
| Session | 6 | Ardour [calls these scripts during audio processing](https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/ardour/session_process.cc#L514-L526). Check block size, transport and event timing accuracy |
| DSP | 48 | [dsp_run or dsp_runmap](https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/ardour/luaproc.cc#L241-L261), audio and MIDI, port maps, state, latency, GUI and export |

Session and DSP scripts require a host designed for real-time processing. Start by testing offline renders with different block sizes. For live processing, separately test memory preallocation, garbage collector behavior, time limits, how processing stops under overload and how it recovers. One option is an isolated process with one block of latency and corresponding latency compensation. This mode limits monitoring, so the interface must make the choice visible. Until these tests pass, keep these scripts out of the regular control environment.

## MCP for the full release

The target profile is [MCP 2026-07-28](https://modelcontextprotocol.io/specification/2026-07-28). The MCP format, DAW command version and project format evolve independently. Track every schema change. An optional field can be added within a version. Changes to units, defaults or required arguments call for a new version with a period of overlapping support. Check legacy Ardour names separately for each argument variant.

- The new server should support [server/discover](https://modelcontextprotocol.io/specification/2026-07-28/server/discover), handle requests without a prior handshake and validate the [required metadata fields](https://modelcontextprotocol.io/specification/2026-07-28/basic). Each request carries the client version and capabilities. A successful response includes `resultType`. State belongs to open projects and application jobs. Provide a [separate 2025-11-25 handshake](https://modelcontextprotocol.io/specification/2025-11-25/basic/lifecycle) for older clients.
- List [tools](https://modelcontextprotocol.io/specification/2026-07-28/server/tools) in a stable order with pagination. For a large catalog, use typed operations grouped by domain and a permission profile. Keep the list independent of the selected clip and previous calls. If an operation is unavailable for a particular object, explain why in the response. Check permissions on every call, even if the client has cached an older catalog.
- Provide [resources](https://modelcontextprotocol.io/specification/2026-07-28/server/resources) for session snapshots, the graph, parameter schemas and progress. Enable subscriptions and long-running jobs according to negotiated capabilities. Without extensions, support start, status and cancel operations with an explicit job ID. Return both a structured result and a text representation. Keep multichannel PCM out of the model context.
- Start with [local stdio](https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/stdio). Enable optional [Streamable HTTP](https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/streamable-http) only by explicit request. Validate Origin and check that headers match the body. Bind to loopback for local access. For network access, use TLS and [MCP authorization](https://modelcontextprotocol.io/specification/2026-07-28/basic/authorization) with token audience validation. Account for differences in transport and cancellation between versions.

### Permissions and acceptance criteria

Define separate permissions for reading project structure, text and audio, controlling transport, editing projects, recording, connecting external ports, loading plugins, exporting and administering the system. Bind each grant to a client, project and expiration time and, where needed, to specific folders or devices. Treat track names, plugin metadata and subtitles as project content. They cannot grant permissions or confirm an action. Through MCP, run only scripts the user has registered in advance. Verify the code hash and allow only operations permitted by both the client’s and the script’s grants. Exclude arbitrary code execution and shell access from the catalog.

1. Test all 95 legacy names with valid and invalid arguments, unit checks, an empty project and stale IDs. Record the type, dependencies and test results for all 178 source files. Assign an owner to each gap, justify the estimated cost and track approval status. Count an entry as ported only after verification.
2. For every operation that changes state, run the same scenario through the GUI, Lua and MCP. Compare the normalized project diff, Undo/Redo results and state after reloading. Before release, every user-facing command must have a binding or an approved exception.
3. Test concurrent changes to the same region from the GUI and two clients, redelivery after a disconnect, cancellation before and after commit and permission revocation between planning and execution. Expect either a single application of the change or an explicit conflict with no partial changes.
4. Run protocol tests on Linux, macOS and Windows with two independent clients. Add tests for malformed messages, permission denials, scenarios without disk access and stopping an infinite Lua loop. Check schemas against actual arguments and responses.
5. During recording at 48 kHz with a 128-sample buffer, issue a stream of read and automation requests. Compare the result with a control run without a client. The workload must cause no additional buffer overruns or underruns, audio thread blocking or unbounded queue growth.
