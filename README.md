# Radour 0.5.0

**English** · [Русский](README.ru.md) <!-- languages -->

Radour is a free digital audio workstation for Linux. It pairs a **Rust and GPUI** editor with the **libardour** audio engine in an independent fork of [Ardour 9.8](https://ardour.org/). Record a band, edit dialogue against picture, or build a mix with MIDI instruments, buses and sidechains.

[Documentation](docs/README.md) · [First session](docs/START.md) · [Linux build](doc/lab/build-linux.md) · [Routing](docs/ROUTING.md) · [Roadmap](ROADMAP.md) · [Releases](https://github.com/deepson/radour/releases)

![Radour GPUI editor with the Studio example, subtitles and effects](docs/screens/studio.png)

**[Install Radour 0.5.0](docs/INSTALL.md)** · [Linux x86-64 preview](docs/release/0.5.0.md) · [Mixer](docs/screens/mixer.png) · [Automation](docs/screens/editor.png). Start with an example and back up your session folders before using your own material.

## What you can do

- Open a working copy of a compatible Ardour session. Connect inputs and outputs, record takes, and edit regions, fades, gain and automation on the waveform.
- Import ASS or SRT subtitles, correct text in the working copy, map roles to tracks and jump between cues with adjustable preroll. Press **Alt+J** to [attach a review note](rust-daw/docs/review.md) to a take, cue or frame and move a frame note to another cut.
- Use **Ctrl+I** to [select](rust-daw/docs/media-import.md) a video's audio stream. In the BWF dialog, **Shift+B** places microphone recordings relative to the drop point while preserving their timing.
- Open the mixer alongside the editor, route sends and buses, change plug-in pins, and try the built-in ACE processors, Octet instrument, piano roll and scenes. Switch between four palettes and save layouts.
- Use [Lua scripts or MCP](rust-daw/docs/control.md) over stdio, or try the FilmCraft editing example. See [studio workflows](docs/WORKFLOWS.md) for practical steps.
- [Export a saved playlist](rust-daw/docs/playlist-render.md) to WAV in Rust without starting the audio server or running plug-ins. Use `--analyze-strip` and `--render-strip` for a track, or `--analyze-mix` and `--render-mix` for a bus or master. The supported signal path includes trim, polarity, fader, mute, pan, and gain and pan automation. Use the editor to export sessions with plug-in processing.

The [Rust/GPUI desktop](rust-daw/README.md) is the only supported editor. Its classic layout is a preference. Live sessions still use the forked libardour engine. The [Rust engine](ROADMAP.md) covers a growing set of offline tasks. Build the [Windows VST host](doc/lab/build-linux.md#windows-vst-host) separately. Wine, Proton and proprietary plugins are excluded.

## Build and install

You need Git with SHA-256 repository support, Bash, C++17, Python 3.10+, [rustup](https://rustup.rs/) and internet access for the first build. These commands target Ubuntu 24.04 with Universe enabled. See the [Linux guide](doc/lab/build-linux.md) for other distributions, install paths and rebuilds.

```bash
# From an unpacked source archive, start inside radour-0.5.0 and skip the next two lines.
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

The build installs GPUI and the engine under `local/`. It protects an existing `local/GPUI`. For a system installation from source, run `./install.sh` as your ordinary account after installing the dependencies. See [installation and removal](docs/INSTALL.md) for the `.run`, Debian, Arch and RPM options.

## Start a session

Use Wayland or X11, a GPUI-compatible graphics driver and an active JACK server or PipeWire with JACK support. Set the sample rate to 48 kHz for the examples.

```bash
./run.sh --cinema
```

| Command | Opens |
| --- | --- |
| `./run.sh --workspace` | Studio editor with your usual profile |
| `./run.sh --music` | Instruments and MIDI example |
| `./run.sh --cut` | Two-clip video example |
| `./run.sh --new "Demo"` | A new session |
| `./run.sh --ardour "/path/Project.ardour" --live` | Working copy of a compatible session |
| `./run.sh` | Empty live session in GPUI |

**Back up the entire session folder**, including `interchange/`. Git ignores working copies in `local/GPUI/exports/`. Save them elsewhere before cleaning, moving or removing your installation. The executables retain the names `daw-lab`, `daw-control` and `daw-video` for compatibility.

Installed sessions normally live under `~/.local/share/radour/exports/`.

## Interface language

New profiles follow the system language and fall back to English.

In the GPUI workspace, press **Ctrl+Alt+P**, then **←** from the first tab. Choose [one of 21 languages](docs/release/0.5.0.md) or **System language** under **Language / EN**. The editor switches immediately and saves the choice in the current profile. If the system language is unavailable, the editor uses English.

To launch in English without changing your preference, run `RADOUR_LANGUAGE=en ./run.sh --workspace`. The `--cinema` demo uses a separate profile. These are preview translations. Third-party plugin editors manage their own languages.

## Test and contribute

```bash
tools/release/check.sh --quick
tools/release/check.sh
tools/release/build-linux.sh --smoke
```

The quick check covers versions, task dependencies, formatting, C++ cue tests and packaging. The full check also runs Cargo tests, Clippy, builds, command catalog checks, PCM rendering, editing and MP4 export. It requires `flac`, `ffmpeg` and `ffprobe`. The smoke test exercises the installed host using the Dummy backend without audio hardware. The [first session guide](docs/START.md) includes manual checks for cues and the mixer.

For Rust-only work, install the [minimal Linux dependencies](tools/release/linux/ci-ubuntu.txt) and the toolchain above, then run `rust-daw/dev.sh build --workspace --locked`. A live session also needs the libardour host.

- [Architecture](docs/ARCHITECTURE.md) · [Contribution rules](AGENTS.md) · [Roadmap](ROADMAP.md)
- [CI for main and pull requests](.github/workflows/ci.yml) · [Linux packages](.github/workflows/linux.yml) · [Release procedure](docs/RELEASING.md)
- Open [index.html](index.html) locally for the searchable offline manual. Historical reports and detailed engineering references are in Russian and may use earlier names or test environments.

## Credits and license

We thank **Paul Davis, Robin Gareus, David Robillard and the Ardour community** for the engine, editor, DSP and session architecture. Radour uses **GPUI** by Zed Industries, **FilmCraft and craft-libs** by ArtCraft, modified **yabridge** code by Robbert van der Helm and **VST3** interfaces by Steinberg. [Credits](CREDITS.md) list revisions, Rust ports, fonts and other contributors.

Radour contributors modified the [Ardour 9.8 source tree](https://github.com/Ardour/ardour/tree/22ed8656c2533e325322ff11831448e5123e0d4b) in December 2026. The combined program is distributed under [GNU GPL version 3](LICENSE), without warranty. Individual components retain their own terms. See [licensing notes](LICENSES/README.md), [upstream COPYING](COPYING) and the [dependency inventory](LICENSES/cargo-linux-x86_64.tsv).

Please report problems with this independent fork to the [Radour issue tracker](https://github.com/deepson/radour/issues).
