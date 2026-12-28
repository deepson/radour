# Radour · Roadmap

**English** · [Русский](ROADMAP.ru.md) <!-- languages -->

Revised December 28, 2026. Version 0.1 sets the baseline for further development. Our priorities, in order, are reliable recording and dubbing, music production, and video editing. We design collaboration features and the browser version to support offline work.

[Three-agent plan](doc/lab/next-three.md) · [Matrix of 272 scenarios](rust-daw/docs/parity.en.csv) · [331 original tasks](rust-daw/docs/backlog.en.csv) · [Measurement history](doc/lab/plan.md) · [Architecture](docs/ARCHITECTURE.md)

## Feature parity rules

Our reference is [Ardour 9.8](https://github.com/Ardour/ardour/tree/22ed8656c2533e325322ff11831448e5123e0d4b). The goal is to preserve the entire DAW, including rarely used features and workflows we discover later. A feature that works in GTK may still be missing from GPUI. For each scenario, we record the client, backend, supported formats, and tests passed. The 240 original scenarios and 32 extensions define the scope. We do not calculate a completion percentage by counting rows.

If a port looks prohibitively expensive, first document the cost, risks, alternatives, and exactly what would be lost. Removing anything from scope requires separate approval from the project owner. The item stays open until then. The implementation may change as long as it preserves the verified result.

## 0.1 baseline

| Area | What has passed software tests | What to test next |
| --- | --- | --- |
| M1 · Recording | GPUI control of libardour, session copies, transport, recording, dialogue cues, save verification | Repeated short takes, disk failure, device loss, physical latency |
| M2 · Music | MIDI, notes and CC, tempo, scenes, Octet, reference renders | Multi-output instruments, hardware controllers, external ports |
| M3 · Workspace | Editor, mixer, waveforms, fades, automation, four themes, separate windows | Performance on large projects, fractional DPI scaling, multiple displays |
| V1 · Video | FilmCraft timing, trimming, splicing, titles, reopening and exporting a sample project | Long variable-frame-rate (VFR) footage, proxies, sync after complex edits |
| Hosts | Embedded and separate editors, keyboard input, test Windows VST2/VST3 plugins with the legacy optional runtime | Reproducible runtime builds, crash recovery, real-world plugins |

These results apply only to the configurations in the [verification log](doc/lab/verification.md). Hardware measurements are still pending. The 0.1 source build includes the basic ACE plugins and Octet. The optional Windows bundle is not included.

## 0.2 release candidate

The [0.2 release notes](docs/release/0.2.md) cover completed changes and limitations. We keep a separate [verification log](doc/lab/verification.md). Testing one configuration does not establish parity for the entire scenario.

- D4. Punch-in, quick locates, preservation of surviving tracks, and a warning when JACK misses a period. GPUI displays saved XRUN positions and lets you jump to them. Testing covered [a run of one hundred takes and 11 scenarios on virtual JACK](doc/lab/lanes/capture-03.md). With [15,000 regions](doc/lab/lanes/capture-03.md#четыре-серии-по-100-остановок-на-15000-регионах), p50 response time after Stop fell from 824 to 751 ms. Next, shorten the pauses during the first 12 stops and the time to resume recording. Test device loss and different storage media.
- IO and PIN. Connection types are now distinct. The interface offers external port hints and lets you select or replace Octet. Expand testing of live reconnection, pin restoration, and external detectors.
- HOST. Windows VST plugins can run in separate processes, and export has safeguards for host failures. Before enabling process grouping by default, compare stability and overhead on target systems. Repeat measurements on real hardware after a separate hardware acceptance test.

## 0.4.1 · Interface language

[GPUI language selection](docs/release/0.4.1.md) supports 21 languages and a system setting. OPS-03 is partially complete. Remaining work includes native-speaker review, narrow controls, Thai line breaks, mixed-script paths and input method editors. Test key bindings, search, numeric formats and names in reopened projects.

## 0.5.0 · One desktop and Linux packages

GPUI is the supported editor. The original GTK editor remains in the v0.4.1 history. Keep libardour for live audio, session I/O, plugin hosting and reference tests while Rust components earn parity. [Installation](docs/INSTALL.md) covers the self-extracting installer, Debian packages, Arch recipe and RPM build.

Next, test on clean distributions and hardware. For Windows, first port the engine boundary, window hosting, file paths and audio devices. Add a cross-build job with a pinned Windows toolchain, then test on a native runner with WASAPI and real VST plugins before publishing an installer.

## 0.4 release candidate

[0.4 changes and limitations](docs/release/0.4.md). Tests from earlier releases retain their original parameters and build numbers.

- Recording tests covered setup failures, rearming, and cleanup of temporary objects created by the recording code. Continue investigating the slow first Stop in a large session. Compare time spent saving, waiting for the graph, and getting a UI response within the same cycles.
- The Rust audio port now covers the internal output graph and master bus for a subset of sessions without inserts. Next, verify the summing order for sends, handle latency, and reconcile processing states. Compare every new routing configuration against the same samples from Ardour.
- Track Windows VST deadline misses separately from input XRUNs. A decision on process grouping requires valid paired runs with matching effective priorities and repeated measurements on a real device.
- Test group gestures, import from Dolphin, and zooming on a physical display. Then work through the remaining parity items in the matrix. Networking and the browser version keep their existing place in the sequence.

## 0.3 release candidate

[Changes and limitations](docs/release/0.3.md) · [Assignments and acceptance testing](doc/lab/team.md).

- Audio. Check playback and waveform display against actual samples, including layers, curve edits, and transitions at block boundaries. Verify the move of group recording and recovery into the standard transport while retaining JACK control. Repeat the D4 series after the next serialization changes.
- Music. Test MIDI events and instrument maps on several devices, output switching during auditioning, and restoration of tuning settings. Continue work on automation and gesture precision.
- Video. Use separate acceptance tests for comment anchors after a recut, VFR accuracy, fractional PCM boundaries, and styled subtitle text. Test compatibility with previously saved projects separately.
- Architecture. Keep full sessions on libardour until the native Rust engine passes the same acceptance tests. Networking, infrastructure, and the browser version come after that milestone.

## Acceptance testing for three parallel branches

Start from the same verified commit on main in separate Git worktrees. The recording branch leads integration. Owners of the other branches must coordinate changes to shared registries in advance. See the [full assignments, file lists, and acceptance protocol](doc/lab/next-three.md).

1. **D4 · radour/capture.** Reproduce stop, rearm, locate with autoplay, and recording failure. Check the length, start, and tail of 100 short takes in a session with 10,000 regions. Test Undo and reopening. Report p50/p95/p99/max for stop time and time until the next take is ready, plus the XRUN count. Any unreported loss of audio blocks release.
2. **IO, PIN, INST · radour/routing.** Make the quick menu and routing matrix consistent for audio and MIDI. Trace the dry voice, the send to the room bus, and the detector that ducks the background. Find the cause of the occasional ardour9-lua crash in tools/lab/music/prepare.lua during session creation. The 0.1 installer uses a static routing layout for this scenario. Route eight independent Octet stereo pairs. In both clients, test arbitrary pin assignments, multiple instances, sidechains, rerouting during playback, history, stems, and reopening.
3. **D6.2–3 · radour/host.** Compare separate and shared processes with identical topology at buffer sizes of 128 and 64 samples, with editors closed and open. Measure the actual scheduling policy, latency, copies, p99.9, PSS, missed deadlines, and XRUNs. Test process failure during recording and export, preservation of dry audio, and parameter recovery. Enable grouping by default only after demonstrating a benefit.

Once the branches pass their own tests, build a single candidate. Record a take against a dialogue cue, save, assign a sidechain, open two editors, terminate the test host, restore it, and compare the export with the reference. Run load tests one at a time with no concurrent builds.

## Next steps for a reliable everyday studio

### Dubbing and audio editing · D1–D4, UX, EDIT, AUTO

- Check sync and latency after a locate against source timecodes. Preserve the choice of external and embedded ASS/SSA/SRT subtitles, libass styles, offsets, and roles. Test overlaps, multilingual content, the log, keyboard shortcuts, and regex searches by speaker. Keep track highlighting and the separate cue lane configurable. Locating respects the lead-in and autoplay setting («Автовоспр.»). Auto Input («Автовход») controls monitoring.
- Compare range selection, region edges, moves between tracks, layers, crossfades, envelopes, and region gain with Ardour. Check how edits affect peaks in both channels down to individual samples. Keep waveforms visible while moving and zooming, record frame latency, and aim for smooth motion on displays running at 60 Hz or higher.
- Finish support for editing automation by the last touched parameter, single-sample steps, range edits, lane heights, group edits, and history. Test mouse button capture across window boundaries, scrolling, keyboard shortcut focus, and dragging files from the file manager.
- Run a separate physical loopback acceptance test. Test device and buffer changes, multichannel recording, the peak counter, recovery, and latency compensation. Until measurements are available, use the label “tested on a virtual device” («проверено на виртуальном устройстве»).

### CPU-intensive processing chains · D5

First, let users explicitly freeze a group of consecutive inserts across an entire track and undo the freeze. Then allow automatic cache reuse only for results proven to be repeatable. Check source samples, processing order, automation, plugin version and state, inputs, sidechain, PDC, preroll, tails, sample rate changes, and playlist boundaries. Reject corrupt or stale caches. Compare PCM for export and recovery. See the [reference experiment](doc/lab/lanes/freeze-11.md).

### Distribution and plugins · D6.1–3, HOST

- In 0.2, GPUI starts on the build machine after relocation without the Waf tree. Check system dependencies on a clean machine and review licenses before releasing a reproducible Linux package. Prepare a manifest, checksums, and corresponding source code. Test startup with a clean profile, upgrades, and rollback. Investigate Flatpak and plugin extensions separately.
- Test native LV2, VST, and other formats against the matrix. Cover isolation by default and per-plugin exceptions, choice of external or embedded editor, multiple open editors, inline graphics, and DAW shortcuts. Test Wayland, XWayland, different DPI settings, GTK system scaling, scan failures, browsing by author and type, and safe thumbnail generation.
- For Windows VST, finish packaging the bundled host. Support choosing a Wine or Proton version and prefix, reusing an existing prefix, confirming EXE launches, and discovering native and Windows plugins in parallel. Determine whether DXVK and VKD3D-Proton are needed. Change Wine scheduling only when justified by trace data. Provide a native path on Windows without Wine.

### Interface and control · M3, D7

Preserve Ardour’s information density and classic layout. Test custom panels, tabs, the editor with a mixer below it, the detailed channel strip, menus, and context actions. Cover client-side window decorations, an option to disable motion, smooth playhead following, large fonts, moving windows between monitors, and keyboard accessibility. Compare the same material at matching DPI settings, including 100%, 125%, 150%, and 200% scaling.

Expand the shared command registry to cover the entire interface. For Lua, MCP, and OSC, document access, argument schemas, state queries, events, revisions, Undo, and errors. Test read permissions and confirmation of risky actions separately. Support hardware control surfaces and standard Lua workflows.

## Music production · M2+

Preserve flexible routing to and from external applications, MIDI and synchronization, tempo and meter maps, and editing in both musical and absolute time. Fill gaps in the piano roll, CC, MPE, step recording, sequencer, scene launching, sampling, and library search. Test multi-output instruments, presets, external effects returns, buses, VCA, panning, analysis, mastering, and stem export. Compare MIDI events and timing with Ardour and audio with a reference using the same processing graph. Test importing and saving in both directions.

## Video editing after the core music workflows

A synchronized video monitor for recording remains a top priority. Expand FilmCraft integration for editing through testable scenarios. The original stream and PTS are preserved. Test background proxy caching, VFR, frame-accurate seeking, pause, an in-editor monitor and a separate always-on-top window, subtitle track selection, sync across cuts, and independent export. The picture and sound must match at the start, after a series of edits, and at the end of long footage.

### V2 · Author review

See the [detailed brief and reference cases](rust-daw/docs/review.md). Authors can review material in the local editor alone. Comments can refer to text, embedded ASS and SRT cues, an audio range, the original samples of a take, or an area of a frame. For two straightforward edits of the same source, users can explicitly transfer a marker with frame verification and a shared ID. Status and history remain independent for now. Add anchors for a cue in a linked edit, a paragraph, a specific occurrence of a repeated frame, and a shared shot library. One change may affect several edits. Preview the affected sections before applying the change, compare takes at their original speed, and let users undo the entire linked change without losing the recording. Keep discussions intact when the chat closes and the project reopens. Support edits with more than 32 sources.

## A fully native Rust engine

- The [playlist-to-master signal path MIX-01…04](doc/lab/lanes/strip-render.md) is available for independent analysis and export. Tests covered gain and pan automation, summing according to saved port connections, and cascaded mono and stereo buses. Next, verify latency compensation and sends, then integrate plugin processors. The main graph stays on libardour until audio output and session recovery match the reference.

- Tests of [envelopes, region playback, and overlapping layers](doc/lab/lanes/automation-vectors.md) in daw-lab-audio covered integer sample positions without region effects. A disk-based PCM loader is available for saved sessions. Next, cover fractional boundaries, region effects and their tails, latency compensation, and full-mix comparisons. Verify actual output after each replacement.

Port one C++ component at a time and run differential tests against Ardour. Preserve session formats, offline rendering, real-time invariants, JACK, PipeWire, and the other audio backends. Test Linux, Windows, and macOS independently, including native windows and plugins. Check older sessions, history, and rollback separately. For final acceptance, Radour’s entire engine must run in Rust without requiring libardour. External drivers and third-party plugins are assessed separately.

## Networking only after audio, video, and 100% Rust

Keep local prototypes and specifications until all three areas pass acceptance testing. Do not develop or deploy network services before then. See the [open server, deployment, and recovery plan](rust-daw/docs/self-hosting.md).

- **C1.** Support collaborative editing with independent cursors and an optional shared transport. Provide a virtual input for a remote microphone, record the original locally for later verification, resolve conflicts, and redeliver operations after a connection loss. An offline session must preserve bit-exact results without a network service, compression, or network activity in the audio processing loop.
- **W1.** Support WebAssembly, AudioWorklet, media storage and transfer, the same command set, and explicit status for unsupported modules. For native plugins, investigate WebAssembly versions, freezing, and a remote host subject to separate approval. Preserve original plugin states when a plugin is missing. Never silently substitute other processing.

- **S1 · Open server.** Support self-hosting on a home server or with another operator. Separate the relay, storage, headless DAW for rendering and streaming with plugins, and web client delivery. Prepare a source build, Docker Compose, and Kubernetes deployment via Helm.
- **S2 · Geographic redundancy.** Test project and media replication, site failure and recovery, protection against two nodes writing simultaneously, and restoration from backup. Publish measured recovery times and data loss for each mode.
- **Separate website.** Create a dedicated website repository outside the public Radour repository. Serve downloads and help from versioned artifacts. A home server can host the website and browser version independently. The desktop app and server must build without the website source code.

## Definition of done

Each change requires a commit, a reproducible test, the configuration, before-and-after results, and checks that an existing session loads and reopens. Measure performance without competing builds. If audio differs, identify the comparison point and justify the tolerance. Before tagging a release, verify a clean clone, the installation procedure, documentation, the license bundle, and the absence of personal data. See the [release procedure](docs/RELEASING.md).
