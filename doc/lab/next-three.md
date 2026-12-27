# Radour · Next development cycle

**English** · [Русский](next-three.ru.md) <!-- languages -->

Plan dated December 27, 2026. Use three top-level Codex chats, each running `gpt-6.3-astra` with `xhigh` reasoning effort. In this round, the lead handles integration alongside the first task. There is no need for a fourth chat to manage the work.

## Starting point

The main branch is `main` in [deepson/radour](https://github.com/deepson/radour). The [plan and results for M1, M2, M3 and V1](plan.md) record the software checks that passed for specific Linux scenarios. In live use, libardour still handles session and audio operations. The interface uses Rust and GPUI. Core migration and full feature parity remain open. The [original matrix](../../rust-daw/docs/parity.md) and [task list](../../rust-daw/docs/backlog.en.csv) define the scope. Row counts do not measure readiness.

Recent changes covered the editor, palettes, windows, Windows VST installation, embedded editors and keyboard focus. The first KDE check on one display at 200% scaling does not cover fractional scaling, multiple displays or every vendor’s native editors. Voice work remains the first priority, followed by music production and then video editing. Physical loopback and external device tests remain deferred. C1, W1 and new video editing features are outside this cycle.

## Starting in parallel

After integrating the dialogs, the lead records the SHA of a clean `main` checkout. Each of the three contributors gets a separate Git worktree starting at that SHA, a separate branch and a separate build directory. Each receives one of the three sections below along with these shared instructions.

> Read rust-daw/AGENTS.md, the current plan and your section. Own the task from reproducing the issue on the baseline revision through integration testing and commit. Use synthetic material, a separate profile and local test devices. For each significant finding, record the command, configuration, baseline result and new result. Leave the installed package, other people's profiles, external connections and other branches untouched. Send the lead the SHA, a list of API changes, steps to reproduce, measurements and remaining risks. Keep unverified scenarios open.

With 12 logical cores and 30 GiB of RAM, start with two build jobs per agent. Use one shared Cargo source cache, three independent `CARGO_TARGET_DIR` directories and three waf build directories. You may use prebuilt libraries from the main checkout read-only if the versions match. If engine code changes, the test must explicitly load the new library. Log the path and SHA-256 of each file actually loaded. Schedule builds and load measurements at different times on the same machine.

## 1. Recording and transport · radour/capture

**D4, REC-05, REC-06, REC-08–11.** The engineer should be able to press Stop immediately after a line, jump to the next cue with a lead-in and record again. Save every received sample exactly once. If recording fails, show the engineer a clear error and keep usable data available.

- Start with the [capture-12 baseline experiment](lanes/capture-12.md). Repeat rearm, seekroll, fail and fail-only on the current branch using Dummy and, separately, from GPUI with virtual JACK. Record which path reproduces the loss of the end of the take. The previous experimental branch alone does not establish that the defect exists in the build being installed.
- Work in `libs/ardour/session_process.cc`, `session_transport.cc`, `disk_writer.cc`, `tools/lab/engine/live.inc.h` and `tools/lab/perf/record_guard*`. Separate recording finalization, history updates, deferred disk writes, peak generation and the return of control to the editor. Keep waits, file operations and memory allocation off the audio thread.
- Acceptance requires checking the length, start and tail of every channel, history, saving and reading the data back. A failed recording must never leave a region that appears to contain a valid take. The test must pass without `--expect-defects`. Compare 100 short takes with 10,000 regions on the baseline and candidate. Report p50/p95/p99/max separately for Stop → editor response and Stop → ready for the next take. Include XRUN and hang counts. Any corruption or silent loss of audio blocks release.
- The lead also maintains compatibility when integrating shared APIs and produces the final build. Keep each area's commits separate during integration.

## 2. End-to-end signal flow · radour/routing

**IO-01/03/09/10, PIN-02/04/05/06/08/09, INST-01.** First check the voice → bus → room send path and a separate detector input for ducking the background audio. Then extend the pin editor to support instruments with multiple outputs.

- In [pins.inc.h](../../tools/lab/engine/pins.inc.h), the current filter excludes instruments and the existing snapshot describes audio. Compare it with `gtk2_ardour/plugin_pin_dialog.cc`. Preserve MIDI, pass-through channels, instance count, sidechains, order and assignments. Test rejection with an older host and rollback when the mapping is incompatible.
- The owner can change `tools/lab/engine/{pins,routes,key_sends,sends}.inc.h`, `view/{rulers/pins,patchbay,connections,matrix}.rs`, test instruments and routing checks. Keep the plugin bridge protocol unchanged.
- Acceptance requires distinct impulses in each of Octet's eight stereo pairs, MIDI through the instrument, detector verification, arbitrary channel reordering and two instances of an effect. Compare the results from the quick menu, matrix, Lua and MCP. Check Undo/Redo, reset, stems, repeated reconnections during playback, closing immediately after a change and opening the copy in both Radour and Ardour 9.8. Test external connections on virtual ports. Restore real hardware connections only when explicitly selected.

## 3. Plugin isolation and bridge overhead · radour/host

**D6.2–3, HOST-05/06/12/14–16.** A test effect failing during recording must leave the source track intact. Use measurements to justify the choice of isolation strategy.

- Work in `tools/lab/winhost/`, `tools/lab/engine/{bridge_module.cc,windows_editor.inc.h,editor_display.cc,test_windows_gpui.py}` and `view/{host,host_keys,windows_vst}.rs`. Use two different synthetic DLLs with independent state and a native effect as a control. Check two editors open at once, rapid window closures, DPI, keyboard handling and parameter restoration.
- Compare separate processes with the current grouping using identical data and the same graph. The [current benchmark](../../tools/lab/winhost/benchmark.py) limits the block count and compares different implementations. Add a paired mode using one implementation. A 300-second run at 48 kHz requires 112,500 blocks of 128 samples or 225,000 blocks of 64. Alternate the A/B order. Run five pairs in each GUI state, with 300 seconds per side. With two states, that takes at least 100 minutes per configuration, excluding warm-up and restarts. Start with 128, then repeat with 64.
- Record the actual thread scheduling policies and priorities, p50/p99/p99.9/max block processing times, missed deadlines, XRUNs, PSS, copy count and latency. Test a child process hanging and crashing midway through recording and export. Require a continuous dry WAV, an explicit render failure, state recovery for each slot and PCM verification. If tail latency worsens or recovery loses data, keep the default grouping scope unchanged. Request a separate mode for the affected group. Base any planned Wine/Proton changes on the resulting trace.

## Acceptance process

1. **Contracts.** Each of the three contributors sends the lead a sample request and response and a compatibility test for the old client. The lead coordinates the extension and is solely responsible for integrating `crates/control/src/lib.rs`, `engine.cc`, `view.rs`, shared documentation and the installer. Owners put local changes to these files in a separate commit.
2. **Parallel implementation.** Run three independent test suites and arrange a round of cross-checks in which each contributor verifies another's result. For a reproducible failure, provide a minimal test and a way to disable the affected change in isolation. A virtual run cannot substitute for a hardware test.
3. **Integration.** Merge recording first, then routing, then isolation. After each merge, save and reopen the same synthetic session. In the combined build, record a take, switch cues, connect a sidechain, open two editors, test a host failure and export after recovery. Separately run Rust fmt, tests, clippy, the matrix, affected C++ tests, `test_cinema.py` and the Lua and MCP checks.
4. **Delivery decision.** Repeat the long measurements sequentially with no competing builds. If a test fails, leave the affected branch out of the candidate. Install one verified build and preserve the previous files. The combined report must include the baseline and candidate IDs, measurement conditions, deviations, IDs that remain open and rollback instructions.

Next are D5, chain caching with invalidation verified against the [freeze baseline experiment](lanes/freeze-11.md), and D6.1, a clean, portable Linux package free of absolute paths from the developer's machine. Public release requires a separate review of licenses and package contents.
