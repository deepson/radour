# DAW Lab plugin hosting, isolation, and caching for processing groups

**English** · [Русский](plugin-host-cache.ru.md) <!-- languages -->

**Status — Engineering specification for a free software fork of Ardour 9.8.** DAW Lab is the working name. The goal is to preserve compatibility with the original host while adding fault isolation and reuse of DSP results. Effects, MIDI instruments, multichannel routing, and automation are equally important. Practical tests include items 5, 6, and 11 of the [voice-over appendix](ardour-today.md).

[The sources share a single tree](fork.md). The reference C++ version of Ardour and the Rust prototype with GPUI currently build separately. The next integration step is a libardour adapter process that will retain control of the session, devices, processing graph, and existing PluginInsert instances. First, document the original host’s behavior and verify access through GPUI. Then port individual components and compare their behavior against the reference. Formats and workflows stay in the [parity matrix](parity.md) until they pass acceptance testing. Any reduction in scope requires separate approval.

## 1. Prototype scope

In [daw-lab-core](../crates/core/src/lib.rs), version 1 of the prototype document contains a PCM source, dialogue cues, Gain and Drive ranges, and a [MIDI pattern](../crates/core/src/midi.rs). Audio range boundaries are integer sample positions. The BLAKE3 key includes the PCM identifier, sample rate, algorithm version, pattern and mix settings, bypass state, and active ranges. Names and the master output level do not affect the key.

[daw-lab-audio](../crates/audio/src/lib.rs) applies gain and saturation to selected sections of a mono file, then [mixes in the built-in instrument](../crates/audio/src/instrument.rs). It keeps the two most recent versions of the result in memory along with their peaks. A cache miss replaces whole buffers. [CPAL output](../crates/audio/src/device.rs) uses two in-process [rtrb](https://docs.rs/rtrb/latest/rtrb/) queues to send and return buffers. Playback smooths level changes, while [WAV export](../crates/audio/src/media.rs) applies a constant gain factor. A bitwise comparison of device output and the exported file is therefore invalid.

The mixer uses [Ardour’s ported fader scale](port.md). A second direct port covers [ChanMapping and part of PluginInsert](pins.md). The model already distinguishes audio from MIDI, retains the first assignment for each key, and routes a shared detector signal to multiple instances. Connecting these mappings to the DSP graph and the pin configuration view is still pending. The prototype’s whole-buffer cache illustrates the boundary between signal processing and the master fader. The sections below propose support for arbitrary plugin groups and a persistent disk cache.

To test the port, set up two compressor instances in the reference session, one on each of two stereo pairs. Feed the same mono signal to both detectors. Compare local pins, buffer numbers, read counts, latency, MIDI passthrough, and the mapping after a restart. Multiple inputs can read the same buffer. Writing multiple outputs to the same location requires an explicit routing rule.

## 2. Plugin instances, formats, and persistence

Retain the existing Ardour insert ID. If an extension requires a UUID, keep a stable mapping to the original ID. Store the format, stable class identifier, build hash, port layout, original name, user label, bypass state, parameters, opaque state, and resource references separately. Filenames and list positions are unsuitable identifiers. If a plugin is missing, leave a placeholder in its slot and preserve the routing, latency, state, and automation curves. Exporting with a missing insert requires explicit consent.

| Format | What the host must preserve and verify |
|---|---|
| LV2 | Identify plugins by URI and ports by symbol. Check required extensions, [block size constraints](https://lv2plug.in/ns/ext/buf-size), latency reporting, and supported event types. Copy associated files according to [LV2 State](https://lv2plug.in/ns/ext/state). |
| VST3 | Use the class UID and ParamID. Restore the processor and controller, negotiate buses, and save the state of both components. Handle input, output, and latency changes through [IComponentHandler](https://steinbergmedia.github.io/vst3_doc/vstinterfaces/classSteinberg_1_1Vst_1_1IComponentHandler.html). |
| CLAP | Use descriptor and parameter IDs. Negotiate [parameters](https://github.com/free-audio/clap/blob/main/include/clap/ext/params.h), [state](https://github.com/free-audio/clap/blob/main/include/clap/ext/state.h), [latency](https://github.com/free-audio/clap/blob/main/include/clap/ext/latency.h), and [render mode](https://github.com/free-audio/clap/blob/main/include/clap/ext/render.h). |
| LADSPA and Lua DSP | For LADSPA, check port numbering and types, default values, and parameter recall. For Lua DSP, check script state, channel count, parameters, and events. |
| VST2 | Test legally available modules for the target OS. Check identifiers, programs, state, editor startup, and restoration of older sessions. Document distribution-specific restrictions separately. |
| Audio Units | On macOS, test AUv2, bus layout, the editor, presets, MIDI events, saving the project, and reopening it on another platform. |

Start isolation tests with a test effect that has adjustable latency. Repeat the scenarios for each supported format on each OS. Cover mono, stereo, and multichannel effects, multi-output instruments, MIDI, and external detector inputs. Track CLAP as a separate extension with its own acceptance tests. For version 1 of the prototype document, preserve the processing order Gain → Drive → instrument mix → master output. Test copies of 9.8 projects through the original Session implementation and reopen them in the reference version.

On Linux, where the format is supported, load the [yabridge](https://github.com/robbert-vdh/yabridge) Linux wrapper for Windows VST2, VST3, and CLAP plugins inside the worker process. Check for Wine, the prefix, the wrapper after synchronization with yabridgectl, and the corresponding adapter. Record component versions and hashes of the wrapper and Windows module. The first version assumes a separately prepared installation. Never modify the global Wine prefix automatically. Require explicit permission to use yabridge process groups because several inserts can then fail together. On Windows, test the native module directly.

## 3. Processes and block transfer

The adapter process separates GPUI from the engine. A plugin crash inside the engine can still interrupt recording. The design calls for an additional worker process to protect recording. The existing in-process mode in libardour remains available. Before enabling isolation for a particular project, verify latency and compare the results.

1. **Scanner.** Open one candidate at a time in a child process, return class and port descriptions, then exit. On a crash or timeout, flag the specific build as problematic. Allow a manual rescan and a new check after the file changes.
2. **libardour adapter process.** This process owns the session and its graph. Its control thread validates routes and manages child process lifetimes. GPUI receives descriptions, snapshots, and command acknowledgments. The control protocol uses a local socket or named pipe to negotiate the version, capabilities, sample rate, block size, and memory limits. Limit message lengths. Set separate timeouts and diagnostics for opening, activation, and shutdown.
3. **Worker process.** A worker handles one instance or an explicitly grouped chain. The main thread owns the editor as required by the SDK. A dedicated thread runs DSP. For background rendering, create a separate instance from a project snapshot. Fault isolation alone leaves the plugin’s file access unrestricted.

For communication between the engine and the plugin process, preallocate shared memory and a single-producer, single-consumer (SPSC) ring buffer in each direction. Fixed-size slots hold planar float32 channels, events, and a header. Include the protocol version, processing plan generation, transport generation, block number, starting frame, valid frame count, channel count, and event count in the header. Check offsets against the size of the memory mapping. Never pass pointers, Rust objects, or ownership of memory across process boundaries.

The writer fills a free slot and publishes its index with release semantics. The reader loads the index with acquire semantics, processes the data, and returns the slot. The writer may reuse a slot only after the reader returns it. Verify the alignment and cross-process behavior of atomics on each platform. A dispatcher first orders events from multiple sources. The audio thread must never wait, perform system I/O, allocate or free memory, or log strings. See the [JACK callback requirements](https://jackaudio.org/api/group__ClientCallbacks.html).

Activation completes once the negotiated configuration is acknowledged. Switch to the new plan at a block boundary. Release old memory mappings only after the audio thread acknowledges the switch and the child process finishes using them. Allocate a new mapping generation on restart. The control thread supervises processes and collects counters.

## 4. Deadlines, latency, and failure handling

In cycle N, the engine publishes input N and reads result N−1. With a fixed period of 128 frames at 48 kHz, each such boundary adds 2.67 ms on top of the DSP latency. Two isolated inserts in series add two periods. Sharing a process saves one period at the cost of a shared point of failure. For variable callback sizes, use an adapter with a fixed internal block size and account for the actual buffering delay.

At each summing node, delay the shorter paths to match the longest one. Align the main and sidechain inputs to the same point on the project timeline. Distinguish between [VST3 latency and tail length](https://steinbergmedia.github.io/vst3_doc/vstinterfaces/classSteinberg_1_1Vst_1_1IAudioProcessor.html). When latency changes, prepare a new plan outside the audio thread and switch at a block boundary. On a seek or loop wrap, advance the transport generation, discard stale replies, and restore the history the effect needs.

Never wait on a missed deadline or a full ring buffer. For an insert, use the latency-aligned dry signal. For a reverb return, use silence. Smooth the transition and increment the failure counter. A missed input breaks state continuity, so resume processing only after restoring the state. Record the dry input on an independent path before the effects. During export, wait for the result outside real time or fail the job. Never include emergency bypass audio in the finished file without confirmation.

Keep the standard low-latency path available for monitoring vocals, instruments, and speech. Test the additional isolation during mixing first. Show latency for each insert and the entire route in the interface. Measure driver latency separately. For offline export, preserve timing alignment across the graph, trim the initial delay padding, and append the tail so the file length matches the export plan exactly.

## 5. Editor windows and automation

Always provide a generic parameter editor in GPUI. Initially, open the native editor in its own top-level window in the worker process. If needed, create a platform-specific child container inside that window. Negotiate size, parent window, and closing behavior according to [LV2 UI](https://lv2plug.in/ns/extensions/ui) and [CLAP GUI](https://github.com/free-audio/clap/blob/main/include/clap/ext/gui.h). Keep DSP running when the window closes. If the interface hangs, allow the instance to be restored from its last confirmed state.

The instance and parameter IDs together identify an automation lane. Starting a gesture reveals the lane. Pinning it keeps it open. Read mode records no movements. In Touch mode, record changes until the gesture ends, then return to the curve over the configured transition time. Tag events by source to prevent recording echoed events twice. All movements in one gesture form a single undo operation.

Sort events within a block by sample offset, then by arrival order. For VST3, use [parameter point queues](https://steinbergmedia.github.io/vst3_doc/vstinterfaces/classSteinberg_1_1Vst_1_1IParamValueQueue.html). A standard LV2 ControlPort supplies one value per processing call. Split a block only if the resulting sizes are permitted. Use [Atom Sequence](https://lv2plug.in/ns/ext/atom) for supported events. If only block-level accuracy is available, indicate this in the interface. On queue overflow, report an error and restore gesture state.

## 6. Reusing the output of a processing group

The user selects adjacent effects on one track, such as a denoiser and a de-reverb processor. The group receives the signal after edits, fades, envelopes, and preceding inserts, **continuously across region boundaries and gaps**. Limit the first caching experiment to one main audio output, known sidechain inputs, and no taps within the group. Normal processing is necessary for feedback paths, output events, and side effects that would be lost when reading cached PCM. If the routing prevents caching, explain why and keep the signal path active.

Cache boundaries are independent of process boundaries. Two effects that already run in isolation can form a single cache group without changing their process assignments or latency. Show the group’s mode, cached ranges, the reason for the last recomputation, and a **Пересчитать** (Recompute) button. Users can expand the group and change any parameter. Until the new result is ready, run the current chain live if there is enough processing time. Otherwise, make it clear that playback is waiting for the render.

**Accuracy criterion.** Compare the group output before downstream effects with a continuous render from a fixed initial state using the same order of operations. Require a bitwise match in deterministic mode. Recheck compatibility whenever the algorithm, computing environment, or offline/real-time mode changes. If reproducibility is unknown, disable automatic cache reuse for final export. An explicit freeze preserves a specific performance as a separate audio asset in the project.

Build the cache key from the schema version, range boundaries, sample rate, format, channel order, block size and partitioning, processing mode, effect order and builds, state, external resource contents, bypass settings, automation, events, and relevant transport context. Include a hash of each input range the result depends on, including the sidechain, and a hash of the confirmed initial state. Use an unambiguous serialization with explicit field lengths when computing hashes. The group label, editor zoom, and downstream fader usually have no bearing on the key. If the fader changes a sidechain input, it becomes an audio dependency.

| Effect behavior | When and how to recompute |
|---|---|
| Memoryless | Recompute affected blocks and dependent outputs. |
| Verified history length H and lookahead L | An input edit over [a, b) can affect output over [a−L, b+H) on the aligned timeline. Round the range out to block boundaries. Load the history and future inputs needed to start processing, then keep only the target range. |
| Adaptive filter or compressor with accumulated state | Start at the last valid checkpoint before the change, accounting for lookahead, or at the beginning. Continue to the end unless the complete state and all remaining inputs are proven to match. |
| Unpredictable processing, external hardware, or live input | Disable automatic caching. Offer to record the output explicitly. |

Propagate edits forward through the graph, including sidechain inputs. For example, at 48 kHz a detector uses 240 future samples and exactly 4800 past samples. A sidechain edit from 10 to 11 seconds requires checking the range from 9.995 to 11.100 seconds, then extending it to cover the dependencies of downstream effects. A conventional compressor’s Release time alone does not establish a finite bound on detector memory.

A preset may omit delay lines, detector history, and random number generator state. Allow checkpoints only after testing process restoration at a checkpoint boundary. If the history length is unknown but reset behavior is demonstrably repeatable, allow reuse of a complete group render. A cache hit for audio alone cannot serve as the starting point for further processing without the state at the end of the block. Account for tail length separately. For an infinite tail, set an explicit render end.

Keep the cache on disk with a size limit. Each disk chunk contains a whole number of processing blocks. For the first benchmark, use chunks of about a second. Chunk boundaries do not reset DSP state. At each checkpoint, store the previous checkpoint’s key together with a hash of the sequence of inputs and events since that checkpoint. Editing an earlier take invalidates stale checkpoints in subsequent chunks even if the local audio matches.

The background process writes a temporary file, verifies its length and checksum, checks that the job is still current, then publishes the result atomically. The reader preloads blocks into memory. A late result from an older revision must never change the active plan. Recompute the result if a file is corrupt. Clearing the cache leaves the project, source files, and explicit freezes intact.

### Reference example from a voice processing session

In the original session, the fader on **Аудио 2** (Audio 2) comes **before** RX 11 De-reverb and RX 11 Voice De-noise. This affects the expected cache behavior. If you select just those two processors and name the group **Очистка** (Cleanup), moving that fader changes their input and requires recomputation. Changing the downstream EQ or the level of the DX PRINT bus should leave the cached cleanup intact. A separate gain stage after the group can reduce the cost of final balance adjustments. Never move existing inserts across the fader automatically, as this would change the processing.

Run three renders on a copy of the session. First, render the entire group from a fixed state with caching disabled to obtain a reference. Repeat with caching enabled after renaming the group and changing the downstream EQ. Verify that the signal matches at the group output and that a cache hit results in zero calls to the group’s DSP. Then change the gain of one region upstream of RX and compare the recomputed result with a fresh full export. If the standard RX reset or restoration of its internal state produces inconsistent results, allow only an explicitly confirmed freeze that preserves the original and provides a button to revert.

## 7. Acceptance tests

* **Hosting parity.** Compare results from Ardour 9.8, the same engine controlled from GPUI, and the experimental isolated path. Check audio, sample-accurate events, active notes just before stopping, channel mapping, and parameter recall after saving. Before each new C++ to Rust port, capture the reference inputs and outputs.
* **Failures.** Terminate the scanner, simulate a DSP hang, fill the ring buffer, and deliver a late block after a seek. Verify that the callback never waits, dry recording continues uninterrupted, bypass latency is predictable, and export reports an error.
* **Timing.** Send an impulse through two parallel paths, change the plugin latency, and repeat with blocks of 64, 128, and 256 frames. After compensation, the impulses must align to the sample. Check the sidechain and the final partial block.
* **Windows.** Move a Windows plugin window from the top left corner to a second display with a different DPI. Repeat clicks, drags, and keyboard input under X11 and XWayland. Compare the parameter ID and value with the generic editor, close the window, and reopen the project.
* **Cache.** Compare a cold render, a repeat render, and a forced render. After renaming the group or adjusting the downstream EQ, the next export must make zero calls to the cleanup processors. Change one item at a time — the sidechain, an earlier take, an impulse response resource, automation at a boundary, and the effect version. Compare each output with the reference, including gaps and tails. Repeat after undoing an edit, canceling a background job, and corrupting one cache file.
