# Radour 0.4.1

**English** · [Русский](README.ru.md) <!-- languages -->

Radour is a free digital audio workstation for Linux. It pairs a **Rust and GPUI** editor with the **libardour** audio engine in an independent fork of [Ardour 9.8](https://ardour.org/). Record a band, edit dialogue against picture, or build a mix with MIDI instruments, buses and sidechains.

[Documentation](docs/README.md) · [First session](docs/START.md) · [Linux build](doc/lab/build-linux.md) · [Routing](docs/ROUTING.md) · [Roadmap](ROADMAP.md) · [Releases](https://github.com/deepson/radour/releases)

![Radour 0.1 on Wayland showing the Studio example with video thumbnails, dialogue cues and a channel strip](docs/release/radour-0.1.png)

**[0.4.1 is a source preview for Linux x86-64](docs/release/0.4.1.md).** Start with an example and back up your own sessions before trying them. Session compatibility, hardware coverage and third-party plug-in support are still limited. This release has no universal installer.

## What you can do

- Open a working copy of a compatible Ardour session. Connect inputs and outputs, record takes, and edit regions, fades, gain and automation on the waveform.
- Import ASS or SRT subtitles, correct text in the working copy, map roles to tracks and jump between cues with adjustable preroll. Press **Alt+J** to [attach a review note](rust-daw/docs/review.md) to a take, cue or frame and move a frame note to another cut.
- Use **Ctrl+I** to [select](rust-daw/docs/media-import.md) a video's audio stream. In the BWF dialog, **Shift+B** places microphone recordings relative to the drop point while preserving their timing.
- Open the mixer alongside the editor, route sends and buses, change plug-in pins, and try the built-in ACE processors, Octet instrument, piano roll and scenes. Switch between four palettes and save layouts.
- Use [Lua scripts or MCP](rust-daw/docs/control.md) over stdio, or try the FilmCraft editing example. See [studio workflows](docs/WORKFLOWS.md) for practical steps.
- [Export a saved playlist](rust-daw/docs/playlist-render.md) to WAV in Rust without starting the audio server or running plug-ins. Use `--analyze-strip` and `--render-strip` for a track, or `--analyze-mix` and `--render-mix` for a bus or master. The supported signal path includes trim, polarity, fader, mute, pan, and gain and pan automation. Use the editor to export sessions with plug-in processing.

The classic GTK editor is still available. The [GPUI client](rust-daw/README.md) and the [Rust engine](ROADMAP.md) are in development. The [optional Windows VST2/VST3 host](doc/lab/build-linux.md#windows-vst-host) builds separately from this fork and verified dependency archives. The source distribution excludes Wine and Proton binaries, proprietary plug-ins and earlier DAW Lab bundles.

## Build and install

You need Git with SHA-256 repository support, Bash, C++17, Python 3.10+, [rustup](https://rustup.rs/) and internet access for the first build. These commands target Ubuntu 24.04 with Universe enabled. See the [Linux guide](doc/lab/build-linux.md) for other distributions, install paths and rebuilds.

```bash
# From an unpacked source archive, start inside radour-0.4.1 and skip the next two lines.
git clone https://github.com/deepson/radour.git
cd radour
sudo apt-get update
xargs -a tools/release/linux/ubuntu-24.04.txt sudo apt-get install -y --no-install-recommends
rustup toolchain install 1.100.1 --profile minimal --component rustfmt --component clippy
export RUSTUP_TOOLCHAIN=1.100.1
tools/release/build-linux.sh --check
JOBS=2 tools/release/build-linux.sh
tools/release/build-linux.sh --smoke
```

The clone tracks the current main branch. The build installs both clients under `local/`. Only system package installation needs administrator privileges. The script protects an existing `local/GPUI` by default. To move the GPUI installation, copy that entire directory, including the bundled Ardour libraries and data. For Windows VST, also move the prepared Wine directory alongside it. GTK and the command-line tools depend on their installation prefix.

## Start a session

Use Wayland or X11, a GPUI-compatible graphics driver and an active JACK server or PipeWire with JACK support. Set the sample rate to 48 kHz for the examples.

```bash
./run.sh --gpui --cinema
```

| Command | Opens |
| --- | --- |
| `./run.sh --gpui --workspace` | Studio editor with your usual profile |
| `./run.sh --gpui --music` | Instruments and MIDI example |
| `./run.sh --gpui --cut` | Two-clip video example |
| `./run.sh --gpui --new "Demo"` | A new session |
| `./run.sh --gpui --ardour "/path/Project.ardour" --live` | Working copy of a compatible session |
| `./run.sh` | Classic GTK client from the local installation |

**Back up the entire session folder**, including `interchange/`. Git ignores working copies in `local/GPUI/exports/`. Save them elsewhere before cleaning, moving or removing your installation. The executables retain the names `daw-lab`, `daw-control` and `daw-video` for compatibility.

## Interface language

In the GPUI workspace, press **Ctrl+Alt+P**, then **←** from the first tab. Choose [one of 21 languages](docs/release/0.4.1.md) or **System language** under **Language / EN**. The editor switches immediately and saves the choice in the current profile. If the system language is unavailable, the editor uses English.

To launch in English without changing your preference, run `RADOUR_LANGUAGE=en ./run.sh --gpui --workspace`. The `--cinema` demo uses a separate profile. These are preview translations. The classic GTK client and third-party plugin editors manage their own languages.

## Test and contribute

```bash
tools/release/check.sh --quick
tools/release/check.sh
tools/release/build-linux.sh --smoke
```

The quick check covers versions, task dependencies, formatting, C++ cue tests and packaging. The full check also runs Cargo tests, Clippy, builds, command catalog checks, PCM rendering, editing and MP4 export. It requires `flac`, `ffmpeg` and `ffprobe`. The smoke test exercises the installed host using the Dummy backend without audio hardware. The [first session guide](docs/START.md) includes manual checks for cues and the mixer.

For Rust-only work, install the [minimal Linux dependencies](tools/release/linux/ci-ubuntu.txt) and the toolchain above, then run `rust-daw/dev.sh build --workspace --locked`. A live session also needs the libardour host.

- [Architecture](docs/ARCHITECTURE.md) · [Contribution rules](AGENTS.md) · [Roadmap](ROADMAP.md)
- [CI for main and pull requests](.github/workflows/ci.yml) · [Manual Linux build](.github/workflows/linux.yml) · [Release procedure](docs/RELEASING.md)
- Open [index.html](index.html) locally for the searchable offline manual. Historical reports and detailed engineering references are in Russian and may use earlier names or test environments.

## Credits and license

We thank **Paul Davis, Robin Gareus, David Robillard and the Ardour community** for the engine, editor, DSP and session architecture. Radour uses **GPUI** by Zed Industries, **FilmCraft and craft-libs** by ArtCraft, modified **yabridge** code by Robbert van der Helm and **VST3** interfaces by Steinberg. [Credits](CREDITS.md) list revisions, Rust ports, fonts and other contributors.

Radour contributors modified the [Ardour 9.8 source tree](https://github.com/Ardour/ardour/tree/22ed8656c2533e325322ff11831448e5123e0d4b) in December 2026. The combined program is distributed under [GNU GPL version 3](LICENSE), without warranty. Individual components retain their own terms. See [licensing notes](LICENSES/README.md), [upstream COPYING](COPYING) and the [dependency inventory](LICENSES/cargo-linux-x86_64.tsv).

Please report problems with this independent fork to the [Radour issue tracker](https://github.com/deepson/radour/issues).
