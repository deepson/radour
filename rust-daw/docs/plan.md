# Plan to port Ardour 9.8 to Rust and GPUI

**English** · [Русский](plan.ru.md) <!-- languages -->

Revision 1.1, 18 December 2026. This plan covers a full multitrack DAW for recording, composition, live performance, mixing, mastering and video work. [Ardour 9.8](https://github.com/Ardour/ardour/tree/22ed8656c2533e325322ff11831448e5123e0d4b) is both the reference for behavior and the source of the code being ported. We will preserve familiar workflows, the placement of key commands and flexible routing. We will test the visual design with prototypes before changing every window.

**Status as of 18 December.** [The M1 recording and M2 music workflows](../../doc/lab/plan.md) have passed software checks on Linux. Hardware tests have been deferred. The full feature port and verification on other platforms remain on the backlog.

[Specification](spec.md) · [Parity tracker](parity.md) · [Task plan (CSV)](backlog.en.csv) · [Builds and Git history](fork.md) · [Pin mapping](pins.md) · [Application-wide API](automation-api.md) · [Available commands](control.md)

## 1. Starting point and release criteria

Waf builds the full C++ and GTK editor. Cargo builds the Rust and GPUI client. In [recording](../../doc/lab/lanes/gpui-live.md) and [music](../../doc/lab/lanes/gpui-music.md) modes, the client controls a separate libardour process over protocol 1.6. The engine works on a session copy and runs a live JACK graph. Its output is checked against an installed copy of the original 9.8 release. The simplified demo project still runs separately.

[Matrix 1.0.0](parity.en.csv) records the initial 0.1 assessment. The introduction to the [detailed tracker](parity.md) describes a separate 0.2 snapshot. **All 272 scenarios across 30 sections are mandatory**, including 240 parity checks and 32 extensions. The plan also includes 50 integration work packages and 9 stage gates. [backlog.csv](backlog.en.csv) contains 331 work items, excluding the header. Items with matrix IDs reproduce the original scenario and acceptance criteria verbatim. Technical tasks do not increase the count of user-facing features.

### How to read the table

* **ID** matches the matrix or follows a pattern such as P1-A03 for a separate task or G1 for a stage gate. The dependency field lists IDs separated by spaces. All listed dependencies are mandatory. An empty field means work can start immediately.
* **Agent** identifies the lead contributor responsible for implementation, documentation and testing. An independent reviewer verifies that the task materials are sufficient to reproduce the result. A10 consolidates the results and asks the relevant feature owner to review A10’s own work.
* **Work status** tracks progress against the plan. An item stays open until it meets all the scenario’s criteria. An inherited mechanism, a demo or a test run alone cannot close an item. As work progresses, add links to the revision, artifacts and independent review result.
* **Risk category** uses the upper estimate. Up to 23 days is normal, 24–49 days is high and 50 days or more is critical. Core replacements are always critical. These categories indicate the scale of uncertainty for planning. Data loss or loss of synchronization blocks release regardless of task size.

## 2. Ten agents working in parallel

| Agent | Area | Exclusive responsibility for changes | Coordinate interfaces with | Engineering days |
|---|---|---|---|---:|
| A01 | Domain model, commands and libardour process | Session lifecycle, IDs, revisions, command history and IPC format. Changes to shared types follow an agreed schema. | A03 and A09 | 354–909 |
| A02 | Real-time processing and devices | Transport, audio thread, backends, driver timing, latency compensation and profiling. | A03 and A06 | 603–1,533 |
| A03 | Recording and project integrity | Recording writer, recovery, playlists, sources, serialization and migrations. | A01 and A02 | 553–1,426 |
| A04 | GPUI and editing | Windows, editor commands, coordinates, timeline, gestures and shared views. | A01 and A05 | 539–1,367 |
| A05 | MIDI and performance | Events, piano roll, step entry, patterns, clips, scenes and musical scales. | A04 and A07 | 494–1,260 |
| A06 | Graph and mixer | Topology, external ports, buses, pin matrix, faders, automation and external mixer panels. | A02 and A07 | 625–1,636 |
| A07 | Hosting, instruments and DSP | Format adapters, plugin processes, editors, instruments and cache validity. | A05 and A06 | 550–1,421 |
| A08 | Media, export and video | Decoders, library, analysis, export, video timestamps and FilmCraft. | A02 and A03 | 509–1,319 |
| A09 | Application automation | Shared API catalog, Lua, MCP, OSC, external commands and feedback. | A01 and A10 | 411–1,058 |
| A10 | Quality, hardware and delivery | Reference runs, platforms, control surface test rigs, documentation, provenance, packaging and release blocking. | Owner of the feature under review | 295–805 |

Each owner publishes an interface and a controllable test double for their component. For example, A04 can drive a window from recorded events while A01 implements the connection. A07 can test a plugin in a test host while A06 builds the graph. The task lead named in the CSV integrates the work through these interfaces. Changes to another owner’s area go through that owner. Compatible contracts and tests land on the main branch first, followed by implementations. Switching the default comes last. A10 coordinates changes to the top-level build.

### First round of parallel work

| Agent | P0, ready to start | P1, after G0 |
|---|---|---|
| A01 | Freeze the ABI and command types. Publish schemas for identifiers, errors, time and session opening. Check two client versions. | Start a dedicated libardour process. Verify the handshake, opening a copy, streaming revisions, closing and restarting with only one owner of the project. |
| A02 | Establish an audio processing baseline. Measure impulse response, callback duration and xruns on Dummy and JACK with three periods. | Synchronize the process clock with the device. Verify start, seek, loop and Stop on Dummy and JACK without synchronous calls to GPUI. |
| A03 | Prepare a project corpus. Provide checksums for copies of sessions spanning multiple versions, with missing material, a long recording and 10,000 regions. | Record and recover the first take. Verify the exact frame count from the selected input and access to the saved take after restarting. |
| A04 | Inventory the original interface. Capture workspaces, shortcuts and action coordinates at two DPI settings. | Drive GPUI from a real session snapshot. Track selection, cursor and waveform must reflect the published revision and survive disconnection. |
| A05 | Establish reference musical events. Verify tick-accurate playback of a reference SMF with a tempo map, chords and CC events on the original system. | Transfer MIDI and musical time. Insert a note on a beat via a command and read it back after changing tempo and reopening the session. |
| A06 | Capture the test mixer topology. Save channel maps, impulse responses and a graph with two parallel inserts. | Build the mixer through commands. Change two tracks, a bus and a send from GPUI. Confirm connections and levels in a fresh snapshot. |
| A07 | Prepare reference plugins. Provide test instances with known latency, tails, controlled crashes and custom UIs. | Connect the first LV2 insert. Verify creation, state retrieval and removal of the test effect in a real session. |
| A08 | Collect reference media. Verify permissions and hashes for WAV, BWF, a multichannel file, VFR video, ASS subtitles and an impulse. | Coordinate independent video preview. The FilmCraft adapter must follow the libardour position without a second audio output or any delay to seeking. |
| A09 | Freeze the API inventory. Map MCP schemas, Lua and commands to an exact source revision and build flags. | Connect Lua and MCP to the same session. The same edit through GPUI, Lua and MCP must yield matching snapshots. Reject stale revisions. |
| A10 | Reproduce both builds. Independently check the 9.8 Git tree and the Rust package. Publish tool versions and run results. | Automate process failure tests. Cover incompatible versions, a broken connection, UI closure and loss of the process during recording. |

P0 needs three groups of user projects. A music project includes a band recording, instruments, a tempo map, chords and scene launching. A studio project exercises multichannel input, an external hardware unit, automation, VCA control and stem delivery. A post-production project covers long video, dialogue lines, frequent seeks and thousands of takes. Keep short synthetic files with known sample values alongside these projects. Use authorized test material for CI.

## 3. Architecture of the first working connection

1. **Separate local process.** A01 builds a small C++ executable alongside the 9.8 branch. It initializes libardour, the engine, the session and the required event loop without the main GTK window. Start by examining the [session utilities](https://github.com/Ardour/ardour/tree/22ed8656c2533e325322ff11831448e5123e0d4b/session_utils) and [luasession](https://github.com/Ardour/ardour/tree/22ed8656c2533e325322ff11831448e5123e0d4b/luasession). Test operations that depend on a GUI context before treating them as available headlessly. Keep engine changes on a derived branch so the original tag remains reproducible.
2. **Versioning and ownership.** The first message negotiates the major and minor protocol versions, available operations, time format, process ID and build ID. An incompatible major version stops the session from opening. In hybrid mode, a single libardour process owns the session, history and device. Disable the demo’s CPAL output for that session. Run the reference and candidate on separate copies of the files.
3. **Narrow interface.** Version 1 covers opening and closing, snapshots, revision-based changes, transport, tracks, one insert, connections, recording and saving. A command carries project and operation IDs, the expected revision and arguments with explicit units. The response gives the confirmed revision or a typed error. When retrying after a disconnect, check the operation ID. A gap in event sequence numbers requires a new snapshot. Pointers and C++ classes remain inside the process.
4. **Separate threads.** Send control messages over a local socket or named pipe. Use a separate bounded stream for meter readings and position, replacing stale values. Request waveform data by range. Keep audio buffers out of GPUI. The audio callback must never wait for IPC, disk, memory deallocation, windows or a network client. The [host specification](plugin-host-cache.md) describes the external plugin process and its separate audio block protocol.
5. **Failure handling.** If the window disappears, stop accepting new commands, finish the current recording according to a verifiable process policy and preserve the log of confirmed blocks. If the engine disappears, the UI must show the disconnection, prevent blind recording retries and offer recovery from the last confirmed state. Reconcile unconfirmed operations against the log. Run the first tests on disposable copies.

## 4. Stages, scope and exit criteria

| Stage | Tasks including the gate | Days of effort | Team days in the model | Groups with tasks in this stage |
|---|---:|---:|---:|---|
| P0 · Reference and contracts | 11 | 42–95 | 6–14 | A01…A10 |
| P1 · Live session through libardour | 11 | 122–335 | 14–38 | A01…A10 |
| P2 · Multitrack recording foundations | 63 | 552–1,439 | 124–315 | SES UX TIME REC IO BACK MEDIA |
| P3 · Editing, MIDI and the full mixer signal path | 69 | 577–1,556 | 185–501 | EDIT REG AUTO MIDI PIN MIX HOST |
| P4 · Composition, performance and music delivery | 76 | 723–1,947 | 153–415 | SYNC REG ROLL STEP CUE LIB PIN MIX INST BACK EXP METER LUA |
| P5 · Integrations and end-to-end parity | 68 | 871–2,467 | 166–463 | UX HOST BAKE MEDIA VIDEO SURF LUA MCP OPS FLOW QA |
| P6 · Hybrid DAW acceptance | 11 | 142–355 | 16–40 | A01…A10 |
| P7 · Incremental replacement of the core in Rust | 11 | 1,782–4,215 | 262–625 | A01…A10 |
| P8 · Standalone Rust and GPUI distribution | 11 | 122–325 | 14–37 | A01…A10 |
| **Total** | **331** | **4,933–12,734** | **940–2,448** | 30 groups |

### P0 and P1. Stable reference and live engine

G0 requires two independently reproducible builds, a protocol schema and baseline measurements. For G1, complete the full cycle from launching the process and opening a copy through recording and editing one take, closing the session, reopening it in 9.8 and checking the exported impulse. Test restarting the client, the engine and an unsupported version separately. If data integrity remains unverified, pause the rollout of direct recording. Continue independent work on test projects.

### P2. Multitrack recording foundations

Connect the devices, editor and global routing matrix. Preserve playlist selection, project versions and history. G2 requires an hour-long test with short takes, crash recovery, a hardware loopback and an actual connection to an external application. Test seeking and recording against a single clock. External clients use shared command IDs.

### P3. Editing and the musical signal path

Integrate region types, musical time, fades, automation, the graph and the first effect formats. One required test starts with stereo input, multiple instances of a mono effect in a single insert, a separate sidechain key and pass-through channels, then changes the number of outputs. Check [pin mappings](pins.md) with impulses and verify that the inline LSP graph appears in the channel strip. G3 requires saving and reopening a project with an identical port map and curves. Moving a region must also move its attached envelope.

### P4. Composition, live performance and delivery

Exercise the complete workflow from a MIDI keyboard and step recording through the piano roll, instrument, sample library, patterns, Cues and a recorded arrangement to an album and stems. Add synchronization, platform drivers and Lua script execution. G4 requires checking that notes, scene changes, feedback, SMF and final files agree across the applicable operating systems. Mandatory compatibility tasks still remain in the matrix.

### P5 and P6. Complete hybrid DAW

Finish the remaining adapters, control surfaces, video, caching, project compatibility and action catalog. G5 requires evidence for every matrix row. In P6, independently retest complete projects and control builds with the reference held fixed. G6 permits replacement of production subsystems only once the entire hybrid workflow has passed verification. Isolated Rust experiments may begin earlier as long as the working engine remains testable.

### P7. Replace the core in stages

Each P7 work package is a project in its own right. Break it into verifiable changes of 5–15 engineering days, each with its own implementation switch. Switch the state model and the audio output over in separate steps.

| Activation order | Subsystems | Checks before activation |
|---|---|---|
| 7.1 | Time values, math functions, envelope evaluation, media indexing | Compare arrays, boundary values and rounding. The [fader](port.md) is the first example of documenting provenance and testing the port. |
| 7.2 | Session model, regions, MIDI, playlists, history and commands | Replay the log in both models, compare the trees and verify reopening. Only the active implementation may save the project. |
| 7.3 | Inserts, automation, cache, export and graph execution plan | Compare two offline renders. Substitute a recorded reference loopback for the external hardware unit, then test the unit separately. |
| 7.4 | Disk buffers, recording, drivers, transport, hardware timing | Compare block boundaries and logs using recorded input, then open the same device in each engine in turn. |
| 7.5 | Windows, API, external applications and distribution | Remove the candidate build’s dependency on the libardour process. Run the entire matrix in standalone mode with a clean profile. |

Compare each implementation offline first. Then run it in parallel against a passive data copy without permission to write files, send MIDI, control hardware or output audio. Every active module needs a procedure for reverting to the previous execution plan at a safe boundary. Do not repeat external actions or recording. If results diverge, keep the verified implementation active and save the input, both traces and the first point of divergence.

### P8. Standalone DAW

The application, model, engine and windows run on Rust and GPUI. Audit remaining native dependencies for plugin SDKs, drivers, codecs and Lua separately. On clean machines without Ardour installed, test startup, dynamic libraries, projects and full runs, including a full-day test. G8 requires all 272 rows to pass acceptance again on the standalone build. Keep the reference available for reproducing defects and testing migrations.

## 5. Estimates and risks

**Total effort is estimated at 4,933–12,734 engineering days, or 22.4–57.9 engineering years**, assuming 220 productive days per year. This preliminary breakdown has no historical team throughput data behind it. The lower estimate assumes existing mechanisms can be ported and test rigs are available. The upper estimate allows for interface redesign, repeated debugging and portability work. Both estimates include verification. Add time for external approvals, procurement and equipment lead times separately.

The estimated time from the start to G6 is **3.0–8.1 years** and to G8 is **4.3–11.1 years**, assuming ten full-time engineering workstreams running in parallel. The conversion to calendar time assumes 220 productive days per workstream per year. This model describes the capacity of a human team. Ten software agents could prepare changes concurrently, but the throughput of review, hardware testing and integration is still unknown. Applying these timelines to autonomous agents requires actual measurements.

The model builds two schedules using the lower and upper estimates from the [CSV](backlog.en.csv). Working backward through the graph, it calculates each task’s longest remaining path, including the task’s own duration. Among tasks whose dependencies have already been scheduled, the model chooses the earliest possible start after accounting for the owner’s availability. Ties favor the longer remaining path, then the lower ID. Each contributor handles one task at a time. Gates G0…G8 separate the stages. The resulting schedule is feasible under these assumptions and does not optimize utilization. P7 also specifies the order for activating components developed in parallel. Integration issues may extend the schedule.

| Risk | What to measure | Response if outside the estimated range |
|---|---|---|
| Headless libardour | Number of operations that require GTK events and time for a closing session to terminate | Keep a minimal compatible event loop in the process and isolate dependent calls in a separate adapter. |
| Recording and state exchange | Lost frames, p95 and maximum Stop latency, time until the next take is ready | Move serialization and view updates off the critical path and repeat the test under the same load. |
| Hosting and hardware | Counts of operating systems, SDKs, physical devices and unavailable versions | Prepare test doubles while looking for an available rig. Keep the item open while the rig is unavailable. |
| Migrating external projects | Number of unsupported nodes, changed routes and resources that could not be restored | Keep the original and the report. Retain the compatible implementation until the project passes the reopen test. |
| Cache and multiple DSP implementations | First differing sample and incorrect cache reuse | Force recomputation of the affected section, then the entire group. Disable the faulty optimization until it is fixed. |
| Scope of new requirements | New actions, build variants and retest time | Assign an ID and update both estimates. Preserve the scope of other sections even if the date has to change. |

After G1 and every four weeks thereafter, compare actual effort and review delays with each owner’s estimates. Break long tasks into verifiable operations and recalculate workload after each dependency change.

## 6. CI and evidence

* **On every change.** Check code provenance, build the affected component, verify schema compatibility, run Rust tests with locked dependencies and the affected C++ tests, load a project and render once on Dummy. Cross-check all 272 unique IDs, acceptance criteria and mandatory status in both tables. Verify that every dependency resolves and that the graph has no cycles.
* **Nightly.** Save reports from both build systems on Linux, macOS and Windows. Compare structures, events, renders and hardware-independent scenarios. Test IPC disconnects, plugin hangs, cache corruption, disk exhaustion and recovery. Compare audio before random dither and verify the encoded result separately.
* **On a test rig before advancing.** Test jackd, JACK over PipeWire, direct PipeWire, ALSA, PulseAudio, CoreAudio, CoreMIDI, available Windows APIs, external applications and physical control surfaces as specified in the matrix. Record the machine model, driver, sample rate, period, versions and load. Initial targets on a rig with 10,000 regions are a p95 response time below 50 ms after Stop, less than 150 ms until the next take is ready and zero lost confirmed blocks. These are design targets. Measurements must establish whether the system meets them. Report disk write time separately.
* **For P6 and P8.** Repeat every variant of each row, including uncommon formats and operating systems, through the applicable GUI, Lua and MCP interfaces. Save the input and build hashes, result, log, deviation and verification artifact. Use a separate copy for each repetition of an irreversible action. Verify delivery of source code, licenses and notices against the [provenance log](heritage.md).

If a feature proves disproportionately expensive, its owner records the measured cost, options for retaining it, impact on existing sessions and estimated maintenance effort under its ID. Only a separate user decision can change whether the feature is mandatory. Record the decision text, date and matrix version in the log. Until then, the corresponding gate stays closed while independent investigations continue. Exclusion from a future release and verified implementation always have distinct statuses.

## 7. All matrix sections

The stages below indicate when each scenario is first implemented and tested in the hybrid version. In P6–P8, each section is retested after the corresponding part of the engine is replaced. Retesting effort is included in separate integration work packages.

| Group | Section | Scenarios | Stages | Owners | Engineering days |
|---|---|---:|---|---|---:|
| [SES](parity.md#section-ses) | Sessions, versions and data integrity | 11 | P2 | A01, A03 | 90–230 |
| [UX](parity.md#section-ux) | Familiar interface and workspaces | 11 | P2, P5 | A04, A09, A10 | 102–265 |
| [TIME](parity.md#section-time) | Time scales, tempo and transport | 10 | P2 | A02, A04, A05 | 80–210 |
| [SYNC](parity.md#section-sync) | Synchronization and external timing | 6 | P4 | A02 | 60–156 |
| [REC](parity.md#section-rec) | Studio recording, takes and monitoring | 11 | P2 | A02, A03, A04, A10 | 128–320 |
| [EDIT](parity.md#section-edit) | Track editing and timeline | 14 | P3 | A03, A04, A08 | 98–266 |
| [REG](parity.md#section-reg) | Regions, gain and attached curves | 9 | P3, P4 | A03, A04 | 73–206 |
| [AUTO](parity.md#section-auto) | Mixer, plugin and control automation | 7 | P3 | A04, A06 | 63–161 |
| [MIDI](parity.md#section-midi) | MIDI signal path, events and files | 11 | P3 | A03, A04, A05, A09 | 88–231 |
| [ROLL](parity.md#section-roll) | Piano roll and note editing | 10 | P4 | A04, A05 | 90–250 |
| [STEP](parity.md#section-step) | Step entry and pattern sequencer | 4 | P4 | A05 | 46–122 |
| [CUE](parity.md#section-cue) | Triggers, scenes and performance workflows | 11 | P4 | A03, A04, A05, A08, A09 | 99–253 |
| [LIB](parity.md#section-lib) | Sample and loop library, auditioning | 6 | P4 | A08 | 48–126 |
| [IO](parity.md#section-io) | Flexible routing and external ports | 10 | P2 | A02, A06 | 80–210 |
| [PIN](parity.md#section-pin) | Plugin pin mapping and sidechains | 10 | P3, P4 | A06 | 96–278 |
| [MIX](parity.md#section-mix) | Mixer, groups and monitor section | 10 | P3, P4 | A02, A06 | 100–265 |
| [HOST](parity.md#section-host) | Effect hosting, formats and windows | 16 | P3, P5 | A04, A07 | 222–618 |
| [INST](parity.md#section-inst) | Instruments and bundled tools | 7 | P4 | A06, A07, A09 | 56–154 |
| [BAKE](parity.md#section-bake) | Caching CPU-intensive processing chains | 5 | P5 | A01, A02, A03, A07 | 65–175 |
| [BACK](parity.md#section-back) | Drivers and real-time engine | 11 | P2, P4 | A02, A10 | 137–378 |
| [MEDIA](parity.md#section-media) | Import, session interchange and compatibility | 10 | P2, P5 | A03, A08 | 140–418 |
| [EXP](parity.md#section-exp) | Export, mastering and reports | 10 | P4 | A04, A06, A08, A09 | 90–230 |
| [METER](parity.md#section-meter) | Metering and analysis | 4 | P4 | A02, A06, A08 | 28–76 |
| [VIDEO](parity.md#section-video) | Video, editing and dialogue | 5 | P5 | A08 | 112–303 |
| [SURF](parity.md#section-surf) | Controllers and control surfaces | 12 | P5 | A05, A06, A09, A10 | 108–324 |
| [LUA](parity.md#section-lua) | Complete Lua environment | 10 | P4, P5 | A01, A07, A09 | 132–370 |
| [MCP](parity.md#section-mcp) | Model Context Protocol and full application control | 12 | P5 | A01, A09 | 126–346 |
| [OPS](parity.md#section-ops) | Porting, operations and release checks | 5 | P5 | A01, A10 | 35–100 |
| [FLOW](parity.md#section-flow) | End-to-end editor and mixer workflows | 10 | P5 | A03, A04, A05, A08 | 60–150 |
| [QA](parity.md#section-qa) | Port coverage and discrepancy checks | 4 | P5 | A10 | 63–198 |
| **Total** | **30 sections** | **272** | P2–P5 | A01–A10 | **2,715–7,389** |
