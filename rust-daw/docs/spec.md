# Specification for a free software fork of Ardour

**English** · [Русский](spec.ru.md) <!-- languages -->

Revision 0.2, December 17, 2026. DAW Lab is the working name for this independent project. The product must remain a full digital audio workstation. Users must be able to open it without video, subtitles, cloud services, AI, or a network connection. The most important test of the transition is whether musicians, audio engineers, and editors can keep working on an existing session with the same sound, editing capabilities, and familiar workflows.

**The standalone GPUI prototype and the installed copy of Ardour 9.8 both work today.** The source tree is checked out at its actual commit. Moving to a shared engine is the next stage, described below. [Running 0.2 and known limitations](../README.md) · [Requirements register](parity.md) · [Milestones and ten roles](plan.md) · [Architecture audit](architecture-audit.md)

## 1. How we assess feature parity

Our reference is [Ardour 9.8](https://github.com/Ardour/ardour/tree/22ed8656c2533e325322ff11831448e5123e0d4b), revision 22ed8656c253. For each platform, record the build flags, backends, dependency versions, plugin set, profile, and devices. The source code tells us which features may be available. Running the application and reproducing a scenario establishes what works in a given configuration.

1. **Features are required by default.** The initial register of 272 scenarios covers 240 parity checks and 32 extensions. A single scenario can cover dozens of variations. Add to the list as gaps emerge. An item marked “not found” requires investigation. A missing feature in the prototype remains a requirement.
2. **Review each discrepancy separately.** For each ID, provide the original scenario, a record of the discrepancy, affected operating systems and projects, and evidence of cost and risk. Document the options for a direct port, retaining the old module, and a replacement, along with a rollback plan and availability through Lua/MCP. Only an explicit user decision on that ID can change the requirement. Budget uncertainty, implementation difficulties, and silence all leave it in force. No exceptions have been approved.
3. **Incomplete builds may ship with a “preview” label.** Acceptance requires comparison results, a regression test, a reviewer, the build SHA, and a list of configurations covered. Report compatibility for opening, saving, interchange, and playback separately. Porting a single formula leaves the rest of the subsystem open.
4. **Test layout changes with a prototype.** Preserve keyboard shortcuts and their editor, button assignments, the relative order of controls, and modifier behavior. Users must be able to reset the new workspace to the classic layout. For visible differences, provide two screenshots at the same scale and demonstrate the same gesture in both versions.

The [parity matrix](parity.en.csv) captures the baseline before 0.2 development. The [backlog](backlog.en.csv) describes work ahead. The [API inventory](ardour-inventory.json) helps detect new actions when updating from upstream. None of these documents measures percentage complete.

## 2. What to port directly

| Area | Source and initial approach | Checks before replacement |
|---|---|---|
| Sessions, transport, recording, and playlists | [libardour](https://github.com/Ardour/ardour/tree/9.8/libs/ardour) continues to execute operations in the hybrid build. A thin C++ adapter handles external commands | Open a separate copy of the result in the reference application. Sources, IDs, positions, layers, crossfades, maps, and history must match |
| Tempo and time | [libtemporal](https://github.com/Ardour/ardour/tree/9.8/libs/temporal) defines conversions and rounding | Test tempo ramp boundaries, meter changes, negative offsets, pull-up/down, and fractional frame rates (fps) |
| Devices and ports | Keep the [Ardour backends](https://github.com/Ardour/ardour/tree/9.8/libs/backends). Distinguish direct PipeWire access from JACK over PipeWire | Hardware loopback, full-duplex recording, and a recovery plan for device disconnection |
| Levels and pin mapping | [PBD](port.md) and [ChanMapping and parts of PluginInsert](pins.md) have already been ported to Rust. The audio UI uses the fader scale | Check numerical references, then route impulses through a real host and restore the saved configuration |
| Hosts, plugins, and control surfaces | Preserve format adapters and instance identity first. Separate scanning, DSP, and window handling into processes | Check [hosting, PDC, automation, and caching](plugin-host-cache.md), worker failure, and state recovery |
| User interface | Use [gtk2_ardour](https://github.com/Ardour/ardour/tree/9.8/gtk2_ardour), themes, key bindings, and workflows as behavioral references. Port one panel at a time to GPUI | Saved positions, focus, HiDPI, touchpads, keyboard use, and programmatic access |
| Scripting and networking | Preserve Lua, signals, DSP, OSC, hardware protocols, and compatibility with the experimental MCP HTTP interface. Introduce a shared registry | Compare state snapshots after the same operation in the GUI, Lua, and MCP. Test all existing scripts separately |
| Video | The [FilmCraft](https://github.com/storytold/filmcraft/tree/290cbd5a9b9369947cff1d260be6a20613bfca13) Rust libraries run in a separate process. The plan calls for external decoders and libass to cover missing functionality | Timestamps must match across the original, proxy, and independent export. A decoder failure must leave audio recording uninterrupted |

Preserve history and attribution. For each port, record the original path, hash, line range, copyright holders, terms, changes in behavior, reference data, and remaining discrepancies. See the [fork instructions](fork.md) and [release conditions](heritage.md).

## 3. Architecture and responsibilities

```text
GPUI  ─┐
Lua   ─┼─► Registry → Permissions and revision check → Session owner → Journal
MCP   ─┤                          ▲                         │
OSC   ─┘                          └── Events and snapshots ─┘
                                            │
                 ┌──────────────────────────┼──────────────────────┐
       Audio loop and MIDI            I/O and analysis         FilmCraft
            │         │            Recording, peaks, cache    PTS, proxies
         Backend   DSP processes        Import, export           Frames
```

**Exactly one owner.** In the hybrid build, the libardour process owns the session, clocking, recording, and device threads. All C++ pointers and queues that manage object lifetimes stay in that process. GPUI receives snapshots of visible ranges and sends commands. Disable the demo player. In the final architecture, Rust implements the same contract. Native interfaces are permitted for codecs, operating systems, plugins, and drivers. Test C ABI compatibility independently of the implementation language.

**Opening a session.** The client and engine compare versions and capabilities. The session gets a UUID, exclusive write access, a revision number, and source locations. A plugin of an unknown class stays in place with its state intact. Preserve unknown XML data or block the write and report the affected nodes. Import into a copy until testing is complete. For the new format, plan for a journal, atomic checkpoints, and export to a compatible snapshot with a discrepancy report.

**Making changes.** An edit request includes operation and project IDs, the expected revision, the target object, the time domain, and parameters. On conflict, return the current revision and the reason. Retrying the same ID must never duplicate a recording or apply a relative change twice. History groups a gesture into one operation. Undo removes references from the edit while preserving previously recorded audio. Position, selection, and view changes stay out of the audio edit history.

**Audio.** Compile the graph outside the callback. The execution plan groups independent work into levels and includes port buffers, sample-accurate events, and latency calculations. Swap in one prepared plan at a period boundary. After acknowledgment, release the previous plan outside the callback. The callback must never allocate memory, write logs, or wait for windows, transactions, decoders, or a mutex held by another process. MIDI and audio share the same block start sample. Reserve queue capacity for Stop. Starting after a locate requires buffers from a consistent generation.

**Time.** Store signed integer sample positions and the sample rate for audio. For MIDI and regions tied to musical time, preserve the original beat positions and tempo map revision. Use rational PTS values and an offset for film time. SMPTE, BBT, and minutes are display formats. Tempo edits move objects according to their time domains. Camera animation follows the transport position. Map screen input through the inverse of the exact camera transform used to draw the view.

## 4. Default layout

The reference is a Russian-language KDE session at 200% scaling. The window content spans 3840 × 2016 physical pixels. The design uses logical units. In the editor, the left strip takes about 110 units and track headers another 200. In the mixer, the list and scenes take about 290 units and each strip about 110. On narrow screens, collapse optional labels and panels first. Avoid scaling every button down in proportion to the window width.

| Area | Behavior and appearance |
|---|---|
| Window | Use custom window decorations from first launch. Support title bar dragging, system resize gestures, minimize, maximize, and close. On macOS and Windows, follow platform conventions for menus, system shortcuts, and hit target sizes |
| Transport | Place the menu and status in a horizontal row. Below it, arrange the transport on the left, two green clocks, tempo, meter, an overview with markers, and workspace switches on the right. Switching views must keep the position and transport stable |
| Editor | Place the selected channel strip on the left, then track headers, then a shared horizontal scale. Clocks, markers, the video ruler, and regions share an X coordinate. Use a thin red playhead, muted waveform colors, and a reddish-brown selection background. Allow users to hide the region list |
| Mixer | Place favorites, tracks with visibility controls, and scenes on the left, followed by channel strips. Pin the master on the right during horizontal scrolling. Keep adjacent faders aligned regardless of insert count. Hidden tracks stay in the audio graph |
| Channel strip | Include color, name, inputs, polarity, inserts in processing order, signal splits, pan, monitoring, M/S, meter, fader, automation, group, and output. Preserve the spatial panner for multichannel audio. Hide empty details as space requires and let users restore them |
| Inserts | Use blue for the fader, green for processing, and ochre for sends. Make the disabled state recognizable without color. Get the LV2/LSP inline display from the plugin’s standard extension. Built-in processors draw their own curves. Show the user-assigned name and plugin class together |
| Other workspaces | Keep Recorder («Рекордер»), Editor («Редактор»), Cue («Очередь»), Mixer («Микшер»), and the option to open a separate window. Make the combined editor and mixer, horizontal device row, piano roll, video, and subtitles rearrangeable panels. Save sizes, display, and docking positions in the profile, with a fallback when a display disconnects |

**What we have tested with a mouse.** In a live session window, we switched between Mixer («Микшер»), Cue («Очередь»), and Editor («Редактор»). The position and selected track stayed intact. In a disposable Atelier session, we added tracks, a MIDI instrument, two buses, and LSP, imported a WAV file, and opened the insert menu and Pin Connections. In manual configuration, the second copy appeared with no connections. The sidechain port was set up separately. These are two independent observations. The published screenshots show only synthetic sessions.

[Editor 0.2](screens/editor.png) · [Mixer 0.2](screens/mixer.png) · [Actual Ardour menu](screens/ardour-menu.png) · [Second instance](screens/ardour-instances.png) · [Sidechain input](screens/ardour-sidechain.png)

## 5. Music and studio work

**Composition.** Record a MIDI keyboard and live bass in one project. Open the notes in the track or in a separate editor. Preserve notes outside the visible octave, channel, note-on and note-off velocities, controllers, sustain, pitch bend, program changes, SysEx, and microtiming. Keep the grid separate from actual note positions. Support snapping, swing, nondestructive quantization, duration scaling, legato, transposition, note splitting and merging, and detection of stuck notes during loop/locate operations. Test SMF 0 and 1 with tempo and meter maps.

**Patterns and scenes.** Keep Step Entry. Add independent track lengths, polyphony, velocity, probability, and step repeats with a reproducible seed. A pattern can be a linked copy or an independent variation. Allow conversion to a MIDI region with Undo. In Cue («Очередь»), preserve grid-quantized audio and MIDI launching, scenes, follow actions, and recording a performance into the arrangement.

**Library.** Index selected folders in the background. Store the ID, original path, format, channels, key and tempo with the source of each estimate, tags, and favorites. Use a separate route for auditioning. When dragging into a project or sampler, let users choose between linking and copying. Support reconnecting external drives, locating missing sources, and working offline.

**Instruments.** MIDI can feed a plugin in the signal path, an external synthesizer, several instances, or a multi-output track. For a drum instrument, preserve separate buses and manual port maps after a kit change. Presets, programs, controllers, state, frozen tracks, and printed stems must survive a restart. Test an insert with MIDI output separately from an effect that uses MIDI for control.

## 6. Editing, the graph, and automation

The audio model distinguishes sources, regions, playlists, tracks, and buses. Many regions can share a source. Each region stores its scalar gain, envelope, fades, and local automation. A left trim computes the value at the new boundary. After a split, the two parts must sum to the original. Moving a region moves its local points. Global points move only as specified by the selected mode. Track time and the source read offset are independent.

**Connections.** Allow all compatible routing directions between tracks, buses, inserts, control ports, hardware, and applications. Another application can receive a stem, return processed audio, and send MIDI simultaneously. If a port disappears, preserve the intended connection, show the missing port, and reconnect only on a stable identity match. Reject zero-delay loops and report the path. Feedback requires an explicit delay boundary and level control.

**Pin mapping.** A pin address includes the insert instance, replica index, direction, data type, purpose, and local number. Store input and output maps, the pass-through path, sidechain consumers, and replication rules. Keep automatic and manual modes separate. In manual mode, adding a replica preserves existing wiring and unconnected inputs remain silent. Test inputs and outputs with single-channel impulses and MIDI markers. Removing a replica preserves the stable IDs of those that remain. See [ChanMapping semantics](pins.md).

**Gestures.** Select a range and drag it vertically. Place guard points before and after the boundaries with the specified smoothing, raise the section by 3 dB, and preserve the shape inside and level outside. Undo the gesture in a single action. In capture mode, clicking a parameter opens its automation lane. For a third-party window, rely on host notifications. If the plugin does not report touches, the last change, built-in editor, and search remain available. Showing a lane does not enable automation recording.

**DSP reuse.** Cache an expensive group of processors together with its dependencies on state, source, automation, sidechains, latency, sample rate, and warm-up boundaries. Changing a label or a downstream fader leaves the cache valid. For external devices, nondeterministic effects, and processors with unknown state history, explicitly print the result or recompute from the start. Always compare real-time and offline results. See the [detailed contract](plugin-host-cache.md).

## 7. Consistent control across interfaces

For every user action, the shared registry must provide a way to discover the action, read its state, execute it, and verify the result. This includes routes, parameters, selection, layout, dialogs, preferences, video, and history. Localize button labels separately. Commands return IDs and data. Invoking a control by screen coordinates does not count as an API. Model each modal dialog as a question with structured response options. For a closed third-party plugin interface, access is limited to what the host can actually read or change. Record gaps in access.

Run one fixed scenario from GPUI, Lua, and MCP on three separate copies. Compare revisions, the snapshot, audio, and restoration of the initial state. Apply the same permission and conflict checks to recording, deletion, and publication commands as in the GUI. Disabling MCP must have no effect on DAW startup. Test compatibility with Lua 5.3.5 and the existing MCP HTTP interface separately from the new API. See the [interface design](automation-api.md) and [16 available commands](control.md).

## 8. Acceptance testing

The first practical milestone is to work on a copy of a real project through libardour. Prepare three datasets covering music recording, multichannel mixing, and post-production. For each, reproduce a silent start, 100 locates, punch recording, one edit cycle, a routing change, saving, reopening, and export. Test a missing video stream and a missing plugin separately. Establish a reference session with two copies of an insert, a MIDI instrument, a sidechain send, and a multichannel return.

First check that complete events and connections match exactly. Then compare audio buffers after compensating for known latency. Require bit-exact results for deterministic operations in the same order. For alternative algorithms, document the measured error and a separate tolerance for each DSP processor. For nonlinear and random processes, repeat the run and compare distributions and listening results. Matching average loudness alone cannot establish that the audio matches. The [plan](plan.md) sets out the criteria for recording, failures, profiling, and releases.
