# Working in parallel on a single Radour build

**English** · [Русский](team.ru.md) <!-- languages -->

Each contributor works on a separate branch in a dedicated Git worktree. All branches start from the same revision. At the start of each cycle, the lead assigns one owner to each shared file, identifies sections of large files that can be edited independently and records the assignments in a local plan. Keep work logs **outside Git** in a shared directory under `local/` in the main working copy. All contributors get its absolute path through `S`. Each worktree has its own `local/` directory.

## Dividing the work

| Owner | Scope | What to submit for verification |
| --- | --- | --- |
| capture | Integration, commands, shared dispatchers, ABI, build | Verified client and log of the acceptance test rerun |
| takes | Recording and recovery across multiple inputs | Per-channel PCM, boundaries and failure log |
| media | Import, positions, channels and read errors | Comparison with the sources and undo of the entire operation |
| meters | Levels, spectrum and peaks | Synthetic reference values at block boundaries |
| wave | Waveforms and caching | Signed minima and maxima, RMS and the cost of repeat requests |
| automation | Envelopes, boundaries, moves and fades | Each preview paired with the applied edit |
| host | Plugins, bridge and isolation | Dropouts, export errors, recovery and latency |
| routing | Routing, instruments and MIDI | Events, session reopening and comparison with GTK |
| cues | Subtitle markup and encodings | Bytes of the original files and the edited section |
| film | Timing grid for a linked cut | Exact frame and source sample numbers |
| review | Local review notes | Transfer, rejection of ambiguous matches and history |
| quality | Independent acceptance testing of the finished package | Checks after reimport and after failures |

This is one way to divide the work. With fewer contributors, combine related areas and keep an independent test run of the installed client. Avoid a separate full build for every small change.

## Shared files

- `TEAM.md` defines roles, areas of responsibility, deadlines and stop conditions. Record your acknowledgment, task, result and limitations in `<роль>.md`.
- `resources/<роль>.txt` shows the status of the latest operation, including the time, scenario name and expected load. Record queue waits too. To replace the file, write a temporary file in the same directory and rename it atomically.
- `contracts.md` records agreed changes to interfaces, data, the ABI and responsibilities. Put questions for a specific role in `inbox/<роль>.md`. Hold the shared `decisions.lock` briefly while appending entries. Release it before starting a test.
- `<роль>.ready` contains only the full ID of the commit being handed over. Update it atomically after local verification. For UI code, specify which results have only been verified in isolated tests. Before merging, the lead checks that the commit belongs to the agreed branch and reviews the list of affected files.
- `STATUS.md` gives a snapshot of progress. A commit on the integration branch still needs acceptance testing. The evidence is a test log that identifies the exact revision and the agreed scope of verification.
- When `STOP` or `RELEASE` appears, contributors stop taking new tasks, finish the current work safely and record the results. The lead handles the release freeze and installation.

Never include the contents of user sessions, installers, prefixes, conversation IDs or credentials in documentation or reports.

## Next task

In `NEXT.md`, assign each role a primary task and one backup task in advance. Keep file assignments separate and give each task a verifiable outcome. After handing over the first SHA, contributors can start the backup task while the lead checks integration. If the backup task is complete or depends on another contributor's change, record what you verified and any blockers in `inbox/capture.md`. The lead checks messages, contributor status and branches after each build and whenever a contributor finishes. A free compilation slot alone does not mean a contributor has finished.

## Local queue on Linux

The [queue script](../../tools/lab/team-slot.sh) coordinates resource use through `flock`, a single directory and a shared `load.lock` file. To start a new round, run the following in the lead's terminal.

```bash
export RADOUR_TEAM_DIR="$(mktemp -d)"
printf '%s\n' "$RADOUR_TEAM_DIR"
```

All other contributors should set `RADOUR_TEAM_DIR` to the same absolute path. Run commands from the root of your own worktree. Here are example commands for three different owners.

```bash
bash tools/lab/team-slot.sh media small wave-input rust-daw/dev.sh test --locked -p daw-lab-audio --test wave_input
bash tools/lab/team-slot.sh capture app general bash tools/release/check.sh
bash tools/lab/team-slot.sh host rt cycle-clock bash tools/release/check.sh --quick
```

The last command illustrates how to get exclusive access for the duration of a run. For an actual measurement, substitute the JACK test command. The following settings apply to jobs submitted through the queue.

| Setting | Default | Purpose |
| --- | --- | --- |
| `RADOUR_TEAM_SMALL` | 3 | Maximum number of concurrent single-threaded small tasks |
| `RADOUR_TEAM_JOBS` | 2 | Cargo jobs for a single shared build |
| `RADOUR_TEAM_RAM_MIB`, `RADOUR_TEAM_DISK_MIB` | 5120, 25600 | Minimum available RAM and free disk space on the volume holding the queue directory, in MiB, before a job can start |
| `RADOUR_TEAM_UNTIL` | 0 | Deadline for admitting new jobs, in Unix time. Set to 0 to disable the check |
| `RADOUR_TEAM_TIMEOUT` | 600 | Time limit in seconds for a running command, excluding time in the queue |

The queue sets `CARGO_NET_OFFLINE=true`. Prepare dependencies in advance. Agree on capacity limits and deadlines across the team. A load test waits for running commands to finish. While it waits for the shared resource, the queue blocks new readers. Commands run from another shell outside the queue bypass this rule.

Exit code 75 means the role is busy. Code 76 indicates that the deadline has passed or that `STOP` or `RELEASE` is present in the shared directory. These conditions leave running operations alone. Code 77 means the resource reserve is exhausted. For commands that start, the queue returns the process exit status, usually 124 on timeout. See `resources/history.log` for the history and `resources/<роль>.txt` for the current status. Keep labels short and free of personal data. To test the queue with temporary files, run `python3 -B tools/lab/test_team_slot.py`.

## Resource use and acceptance testing

On a test system with six cores, 12 threads and 30 GiB of RAM, three single-threaded small checks and one shared GPUI build with two Cargo jobs worked well. For this configuration, keep at least 5 GiB of RAM available and 25 GiB of disk space free. Monitor I/O latency and the size of build directories. Tune the limits for each machine. Prefer separate build directories and shared, verified, read-only test inputs. For large caches, use file system reflinks where supported.

Editing source files and reading results do not require the queue. Resource-intensive jobs use the shared `load.lock` file. Compilation and functional checks take shared locks. Comparing audio processing times and checking JACK continuity require an exclusive lock. Process exit must release all occupied slots. Split long runs into individual measurements. Let queued checks run before the next measurement. Never run multiple builds in the same Cargo target directory or hold a lock while writing a report.

Before handoff, the lead checks for conflicts and runs the [full suite](../../tools/release/check.sh) and targeted tests on the exact integration revision. The lead rebuilds affected native libraries and checks the package in an isolated profile, including reopening sessions, verifying data integrity and testing invalid operations. For performance measurements, record the block size, channel count, sample rate, backend, system load and differences between virtual and hardware tests.
