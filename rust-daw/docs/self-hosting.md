# Self-hosting Radour

**English** · [Русский](self-hosting.ru.md) <!-- languages -->

These are design requirements for a future stage. The source tree currently includes a [local model for collaborative editing](collab.md). This release includes no server, network audio, deployment images, or website infrastructure.

## When to start

Begin network implementation only after audio, music workflows, video, and the migration of 100% of Radour’s own engine to Rust have passed acceptance testing. Until then, limit work to local checks of formats and component boundaries. Prerequisites include saving and reading working copies, interactive recording, offline rendering, MIDI and PCM comparisons, video with accurate PTS, plugin support, and reference scenarios on supported operating systems. Verify that the engine builds without libardour for production workflows. Assess external drivers, system APIs, and third-party plugin libraries separately. The move away from C++ must preserve the ability to open older sessions.

Normal startup must remain fully offline. With collaboration disabled, there must be no network operations, background connections, extra PCM conversions, or waits on the audio thread. Verify identical PCM output by repeatedly rendering a fixed, deterministic processing chain in an isolated environment with networking disabled.

## What ships where

| Component | Contents | Independence test |
|---|---|---|
| Open-source server | Service source code, API and data schemas, migrations, image builds, Docker Compose, Helm, example environment variables, tests, and recovery instructions under an open license | Deploy from source on a clean machine without a developer-issued account or a proprietary control service |
| Lightweight client | WebAssembly, AudioWorklet, capability checks, local media, and a connection to the selected server | Build locally and independently. A service may serve the prebuilt package at a separate address |
| Project website | A separate repository and publishing process for pages, downloads, navigation, search, and help presentation | Keep website source code, domain settings, secrets, and site configurations out of the public Radour tree. A website outage must leave existing sessions unaffected |
| Home installation | One possible host for the relay, compute workers, web client, and website | Never hard-code its address in the application. Provide a separate setting for each destination. The operator can enable each role independently |

Projects can remain private when the server code is open source. Developer documentation, the user guide, and licensing information continue to ship with Radour. The website receives a versioned export of the help content and a release manifest listing the version, platform, size, and checksum. The application build is independent of website publication.

## Server roles

1. **Projects and history.** Use stable object and operation IDs, check the base revision, and store source media by content. Redelivering an operation must be safe. Show conflicting edits to the author. Keep presence and playhead position separate from durable history. Each participant can use an independent playhead or follow a specific participant. Another participant’s locate must never start local recording.
2. **Relay.** Forward commands, changes, presence data, and an optional monitoring stream. Require local confirmation for microphone access and input assignment. Clear the selection when permission is revoked. Record the original at the source, then verify its length, checksum, and timing against the timeline. Mark gaps. Never substitute the monitoring stream for the original take.
3. **Headless DAW.** Run the same Rust engine without a window for playback, streaming, rendering, and processing inserts unavailable to the client. Before opening a session, check each plugin’s format, version, state, authorization, and latency. Offer local processing, freezing, or remote execution with explicit consent. If a plugin is missing, preserve its state, show the problem, and never present dry audio as processed. Do not transfer binaries or licenses automatically. Isolate different users’ sessions. On connection loss, preserve local work and offer recovery.
4. **Web client.** Let the selected site serve the same WebAssembly build, including a lightweight mode for controlling a headless session. Clearly distinguish local, remote, and frozen processing in the interface. Check protocol version compatibility before work begins.

## Deployment

- **Single machine.** Provide one Docker Compose file with profiles for the relay, storage, headless processing, and web client. Document startup from the sample configuration, the initial account, volumes, backup, migration, and rollback. To pass on a clean node, start the services, connect two clients, and restart with the project intact.
- **Cluster.** Ship a Helm chart for Kubernetes with separate services, readiness and liveness probes, resource requests, external storage support, and placement rules for compute workers. Measure latency-sensitive processes separately. A restart or upgrade must never start another user’s recording or destroy project state. Specify what happens if a node shuts down during a render.
- **Checks for both deployments.** Use the same image versions, verify schema compatibility, and back up before migration. Keep operator configuration and secrets out of Git. Test session access, file delivery, and third-party code execution separately. Both test suites must cover starting the application and saving projects without a server.

## Geographic redundancy

Start with an active site and a standby site for each project. Only one writer may hold the write lease, and it must verify the lease before committing changes. If ownership is uncertain, block competing writes while allowing local editing to continue. Replicate the project journal and immutable media separately. A snapshot is ready for recovery only after all its dependencies have been verified. Keep versioned backups in addition to replication.

Provide two acknowledgment modes. In synchronous mode, wait for the second site before acknowledging a critical edit. Keep that wait off the audio thread. In asynchronous mode, show the replication lag and the last fully protected revision. Recover the tail of a live recording from the local original. A failure during an incomplete transfer must never produce a false acknowledgment.

Test across two independent sites. Cover active node failure, a network partition while both nodes remain operational, storage failure, write lease expiry, standby promotion, the return of the former active node, and restoration from backup at an empty site. At each step, measure actual recovery time (RTO), the amount of acknowledged data lost (RPO), stream gaps, and whether media match. If one site fails in synchronous mode, all acknowledged edits must survive. Agree on latency and RPO targets for asynchronous mode based on measured results. Until those measurements are available, make no promises of uninterrupted streaming or a fixed recovery time.
