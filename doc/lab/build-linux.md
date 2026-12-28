# Building and installing Radour 0.4.1 on Linux

**English** · [Русский](build-linux.ru.md) <!-- languages -->

This guide covers building Radour from source on a Linux x86-64 development machine. You need Bash, the standard GNU utilities, Python 3.10+, a C++17 compiler, and Rust with Cargo. You can start without keys or caches from your previous machine. Run the commands from the root of the extracted archive or Git clone. Use a separate writable directory with no spaces in the path. Ardour’s bundled CLI wrappers insert the installation prefix directly. Replace the Cyrillic path placeholders in the examples with your own paths.

## Dependencies

On Ubuntu 24.04 with Universe enabled, start with the [package list](../../tools/release/linux/ubuntu-24.04.txt) for this release. It draws on [Ardour’s dependencies in Noble](https://packages.ubuntu.com/en/source/noble/amd64/sound/ardour) and the [LV2 headers](https://packages.ubuntu.com/en/noble/lv2-dev). On other distributions, check package names with pkg-config. Only system package installation requires sudo.

```bash
sudo apt-get update
xargs -a tools/release/linux/ubuntu-24.04.txt sudo apt-get install -y --no-install-recommends
```

Install [rustup](https://rustup.rs/) for your user account. The following example pins the compiler version used to prepare the release. On its first run, Cargo needs access to the crates.io registry and the Git repositories listed in `rust-daw/Cargo.lock`.

```bash
rustup toolchain install 1.100.1 --profile minimal --component rustfmt --component clippy
export RUSTUP_TOOLCHAIN=1.100.1
tools/release/build-linux.sh --check
```

The script checks essential executables, Python 3 availability under both `python` and `python3`, pkg-config packages, C++ headers, and the Cargo workspace layout. The Waf and Cargo builds perform the final checks on headers and libraries. The script leaves system packages and audio server settings unchanged.

On other distributions, look for these dependencies.

- Clang and libclang for bindgen, GCC with g++, GNU gettext, binutils, Git, CMake, and pkg-config.
- ALSA, JACK, PipeWire and SPA, libsndfile, libsamplerate, FFTW3f, Vamp, aubio, Rubber Band, liblo, TagLib, FLAC, and Ogg.
- LV2 1.18.6 or later for Octet, plus Lilv, Serd, Sord, and Sratom.
- GLib and glibmm 2.4, libxml2, Boost 1.68+, nlohmann/json (`nlohmann-json3-dev` on Ubuntu), Cairo and cairomm, Pango and pangomm, libarchive, curl, Wayland, XKB, and X11 with XTest and XComposite. The separate GTK2 helper requires GTK2. The virtual display for plugins requires Xvfb.
- For the sample library tests, install the `flac` utility alongside libFLAC. The demo video requires FFmpeg and ffprobe. The legacy GTK client’s video monitor also requires headers for libavformat 62+, libavcodec 62+, libavutil 60+, libswscale 9+, and libass 0.17+. If that Waf option is unavailable, the GPUI video process still builds separately with FilmCraft.

## First installation

```bash
JOBS=2 tools/release/build-linux.sh
tools/release/build-linux.sh --smoke
```

The script builds the Rust subtitle library, runs the [Waf build](../../tools/lab/build.sh) with a local installation prefix, then builds the Cargo workspace with `--release --locked`. The libardour host and editor helpers use the same Waf headers and libraries. All three tutorial sessions use synthetic media. The Music session starts with an empty [routing template](../../tools/release/linux/Music.template.xml) prepared in advance with [prepare.lua](../../tools/lab/music/prepare.lua). The installer generates six MIDI files and embeds the bank from the current build in Octet’s saved state. This avoids unreliable rerouting of 16 outputs through Lua during installation. Once the automated checks pass, the script installs the result in a new directory.

| Directory | Contents |
|---|---|
| `build/` and `share/` | Libraries and data needed to build and run the development host |
| `local/Studio/` | GTK compatibility client, CLI, and Ardour 9.8 support files |
| `local/GPUI/` | Radour, the video process, host, Octet, examples, and launcher |
| `local/GPUI/exports/` | New working copies of user sessions and exported files |
| `rust-daw/target/` | Default Cargo build artifacts and the static subtitle library for Waf |

**Keep working copies separate when moving or cleaning up the project.** In a GPUI 0.4.1 installation, `host/lib` contains copies of the Waf libraries, and `host/ardour` holds configuration, data, plugins, backends, and panner modules. Manual builds made with `tools/lab/engine/build.py` without the installer retain references to the development tree. GTK and the CLI depend on the installation prefix. When moving your work, save entire session folders with their media files and keep separate copies of any linked external media. Git ignores `local/`.

After copying, run `(cd local/GPUI && sha256sum --quiet --strict -c SHA256SUMS)` to verify the contents. The manifest covers the executables, examples, host, and launcher as installed. Check sessions in `exports/`, profile changes, and the external Wine kit separately. The bundled checksums help detect damage during transfer. Verify the origin of the files before running them.

You can move the entire `GPUI` folder elsewhere on the same system. Choose a writable directory with no colon in its path. Keep the optional `DAW-Lab-Linux-67` folder for Windows VST alongside it. Binary compatibility of dependencies across distributions is untested. On a different computer, we recommend rebuilding the client and configuring your plugins again. On Linux with Bubblewrap, the following command tests a new path containing spaces and Cyrillic characters in an isolated namespace without access to the build tree.

```sh
python3 -B tools/release/linux/test_relocation.py local/GPUI
```

The base build supports the bundled ACE and Octet plugins. It excludes proprietary plugins, Wine, the Windows VST environment, and older optional plugin collections. Some interface options require the corresponding add-on kit. The legacy `./run.sh --box` command applies to separate distributions.

## Plugin editors

Embedded editors require Xvfb even when the main window runs on Wayland. The Ubuntu package list includes it. If your system lacks `/usr/bin/Xvfb`, pass `--xvfb /путь/к/Xvfb` when building. The script installs that trusted local executable in `GPUI/host`. It still needs compatible libraries and XKB keyboard data. The script leaves proprietary plugins and your prefixes out of the build directory.

## Windows VST host

If you have a trusted local copy of the DAW Lab Linux 67 kit, you can prepare a standalone installation with Wine. Build the base application first to obtain the two scanners in `local/Studio`. You need Python 3.12+, GCC with C++20 support, Wine development tools including `wineg++`, Ninja, patch, and headers for D-Bus, libsystemd, and XCB. The sources for the clients and worker process are in [winhost](../../tools/lab/winhost/README.md). [SHA256SUMS](../../tools/lab/winhost/SHA256SUMS) lists the nine required SDK and header library archives. By default, `inputs.py` runs offline. With `--fetch`, it downloads missing archives from GitHub.

```bash
python3 -B tools/lab/winhost/inputs.py local/winhost-sources --fetch
python3 -B tools/release/linux/wine_kit.py --parent local/windows \
  --from-kit /путь/к/DAW-Lab-Linux-67
bash tools/release/build-linux.sh --tree . --output local/windows/GPUI \
  --winhost-sources local/winhost-sources
bash tools/release/build-linux.sh --smoke --output local/windows/GPUI
local/windows/GPUI/start.sh --ardour local/windows/GPUI/examples/Studio/Studio.ardour --live
```

The first kit preparation command verifies Wine, DXVK, and VKD3D-Proton files against the checksums in a local manifest. Make sure you know where the kit came from. The script skips third-party prefixes, plugins, and yabridge executables. It takes the scanners from the current Studio installation. Keeping `DAW-Lab-Linux-67` next to `GPUI` preserves the plugin catalog identifier. If the kit is already there, skip preparation or verify it with `python3 -B tools/release/linux/wine_kit.py --parent local/windows`. Building a redistributable Wine package from source and checking redistribution rights remain planned work.

After moving the installation, run `python3 -B tools/release/linux/wine_kit.py --parent local/windows`. The installer records Wine, DXVK, VKD3D-Proton, both scanners, and their libraries in `RUNTIME-SHA256SUMS`. Running the check again detects changed, missing, and added files. For older kits without this manifest, the script reports the limitation and checks only executable locations and formats. The manifest provides a baseline for comparison with your own build. Verify the source of the kit separately.

After startup, open Windows VST in **Параметры** (Settings), select a Wine prefix, choose **Найти всё** (Find all), then **Активировать профиль** (Activate profile) to activate the catalog. For EXE installation, select only a trusted file. Scanning with activation loads plugin code. Back up an existing prefix before opening it with a different version of Wine. Compatibility with individual commercial plugins needs testing.

## Running Radour

Live mode requires Wayland or X11, a graphics driver compatible with GPUI, and a running JACK server or PipeWire with JACK support. The server sample rate must match the session rate, which is 48 kHz for the examples. To use PipeWire’s JACK support for this launch only, run `pw-jack ./run.sh --gpui --cinema`. Select an output in the routing matrix.

```bash
./run.sh --gpui --cinema
./run.sh --gpui --music
./run.sh --gpui --example --live
./run.sh --gpui --version
```

If you have several builds, set `RADOUR_GPUI` to the absolute path of the GPUI directory containing `start.sh`, `bin`, and `host`. This variable applies to `--gpui`, `--video-export`, `--music-wav`, and `--music-editor`. If the installation is incomplete, the launcher stops and explains what is missing. With the variable unset, it searches `local/GPUI` and the directory alongside the repository as usual. Set the Studio path separately with `PREFIX`.

Run the examples one at a time. Before opening an existing session, back it up and close other editors. Create a directory for new copies outside the original session folder. Replace the session file path in this example.

```bash
mkdir -p "$HOME/RadourSessions"
./run.sh --gpui --ardour "/путь/к/сессии.ardour" --live --out "$HOME/RadourSessions"
```

See the [editor guide](lanes/gpui-workspaces.md) and [music guide](lanes/gpui-music.md) for keyboard shortcuts and limitations.

## Testing and rebuilding

The `--smoke` check runs without a display or a connection to audio hardware. It checks the version, opens copies of Base and Music in libardour with the Dummy backend, verifies that the original Base file is intact, checks the contents of Studio, and tests loading Music instruments and buses. It also checks WAV recording, the command catalog, and importing a test video into FilmCraft. Test physical audio recording, graphical plugin editors, and long-term latency separately.

Run the full Rust checks from the repository root with `bash tools/release/check.sh`. The isolated GUI test also requires Bubblewrap with user namespaces enabled, Xvfb, ImageMagick 7, XTest, Vulkan, D-Bus, PipeWire, and WirePlumber. If the system Xvfb is in `/usr/bin`, you can omit its directory.

```bash
python3 -B tools/lab/engine/test_cinema.py --gpui local/GPUI
```

When rebuilding, use a new directory to preserve existing working copies. The following example reuses **previously built** Waf artifacts and CLI tools from the same revision. If the libraries, ABI, or Waf settings have changed, omit `--tree "$PWD"` and run a full build again. Set `RECONFIGURE=1` to force Waf to rerun configuration.

```bash
tools/release/build-linux.sh --tree "$PWD" --output local/GPUI-next
tools/release/build-linux.sh --smoke --output local/GPUI-next
local/GPUI-next/start.sh --ardour "$PWD/local/GPUI-next/examples/Studio/Studio.ardour" --live
```

By default, `--tree` looks for the CLI in `TREE/local/Studio`. For another compatible installation prefix, pass `--studio /путь/к/Studio`. Give each independent Git worktree its own `CARGO_TARGET_DIR` and Waf build tree. With a complete Cargo cache, you can set `CARGO_NET_OFFLINE=true`. If dependency resolution fails in offline mode, first run `cargo fetch --manifest-path rust-daw/Cargo.toml --locked` with network access.
