# Working on Radour

**English** · [Русский](AGENTS.ru.md) <!-- languages -->

Radour is a general-purpose DAW and an independent fork of Ardour. The Rust/GPUI client controls libardour in a separate process during live sessions. The tree also includes the GTK client and isolated experiments. The names `daw-lab`, `DAWLab` and `dawlab-*` occur in paths, profiles, ports and the ABI. Check compatibility before renaming them.

## Start in a new clone

1. Read the [README](README.md), [roadmap](ROADMAP.md) and nearest nested AGENTS.md. Run commands from the Git root unless a different directory is specified.
2. Record `git rev-parse HEAD` and inspect `git status --short --branch`. For parallel development, use a separate branch and worktree per area. Keep Waf builds, Cargo targets, profiles, test sessions and ports separate. Agree on who owns shared schemas, integration and the final build.
3. Follow the [Linux installation guide](doc/lab/build-linux.md). Rebuild on a different computer. Old Waf caches, plug-in indexes, library symlinks and Wine prefixes may point to the original machine.
4. Reproduce issues with synthetic material. For parity work, include an ID from the [backlog](rust-daw/docs/backlog.en.csv). Compare against [Ardour 9.8](https://github.com/Ardour/ardour/tree/22ed8656c2533e325322ff11831448e5123e0d4b) with the same settings and data. Record new discrepancies. Agree on any exclusions from parity separately.

For the first Linux x86-64 build the installer creates `local/GPUI`.

```sh
bash tools/release/build-linux.sh --check
JOBS=2 bash tools/release/build-linux.sh
bash tools/release/build-linux.sh --smoke
```

For a rebuild, pass a fresh directory via `--output` and use the same path for verification. Launch the default installation with `./run.sh --gpui --cinema` and a test audio server.

## Where to start

| Change | Guide |
|---|---|
| Rust, time model, MIDI, processing, GPUI, Lua and MCP | [rust-daw](rust-daw/AGENTS.md) |
| Audio graph, capture, transport and session persistence | [libardour](libs/ardour/AGENTS.md) |
| Native editor and shortcuts | [GTK](gtk2_ardour/AGENTS.md) |
| Client IPC, plug-ins, bridge, test rigs and measurements | [tools/lab](tools/lab/AGENTS.md) |
| Reports and plans | [doc/lab](doc/lab/AGENTS.md) |
| Public packaging scripts and CI | [tools/release](tools/release/AGENTS.md) |

## Invariants

- Test saving on fresh working copies in an isolated profile. Preserve originals, snapshots, history, source IDs and unknown fields. Verify reopening, Undo/Redo and rollback on failure. Silent audio loss blocks release.
- Keep waits, locks, memory allocation and deallocation, file operations and UI calls out of audio callbacks. Prepare resources ahead of time. Surface errors to users. Offline accuracy must be independent of optional network modules.
- For actions, document scope, units, defaults, limits, state changes and availability in the UI, Lua and MCP. Retain local confirmation for sensitive actions.
- Preserve authorship and notices for direct ports. Record the repository, revision, path, changes and an equivalent test. Check [credits](CREDITS.md). Keep private sessions, profiles, keys, commercial plug-ins, plug-in state and third-party installers out of Git.

## Parallel work

Follow the [module ownership plan and shared queue rules](doc/lab/team.md). Agree on owners for shared files, the test budget and acceptance order. Keep working status local.

## Before handoff

Run `git diff --check`, `git diff --cached --check`, `bash tools/release/check.sh` and tests for each changed module. Rebuild affected libraries and the host for changes to native code. Report the SHA, commands, conditions, observed results and skipped checks. Distinguish unit tests, synthetic integration and physical hardware tests.
