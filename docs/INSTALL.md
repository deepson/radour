# Installing Radour on Linux

**English** · [Русский](INSTALL.ru.md) <!-- languages -->

The [0.5.0 preview](https://github.com/deepson/radour/releases/tag/v0.5.0) targets x86-64 Linux. Choose one installation method. All packages own `/opt/radour`. Remove the old installation with its original installer or package manager before changing methods. Back up session folders with their media.

## Ubuntu 24.04

Download the Debian package and its matching `.sha256` file. From the download directory run

```bash
sha256sum --check radour_0.5.0_amd64.deb.sha256
sudo apt install ./radour_0.5.0_amd64.deb
radour --version
radour
```

APT resolves runtime dependencies. Use `sudo apt remove radour` to uninstall. The build targets Ubuntu 24.04. For a different Debian release build locally with `--deb` against that release's libraries.

## Standalone installer and portable archive

Use the `.run` file on a compatible system with the required shared libraries already installed. Check the external digest **before** running the file. The internal check covers the compressed payload. Neither replaces verification of the download source.

```bash
sha256sum --check radour-0.5.0-linux-x86_64.run.sha256
bash radour-0.5.0-linux-x86_64.run --check
sudo bash radour-0.5.0-linux-x86_64.run
radour --version
radour --cinema
```

This creates `/usr/local/bin/radour` and a desktop entry. Repeat the command with a newer installer to update. An existing foreign installation, modified files or extra files will stop replacement. To remove an unchanged installation run `sudo bash radour-0.5.0-linux-x86_64.run --remove`.

For a rootless trial use `bash radour-0.5.0-linux-x86_64.run --extract "$HOME/Radour-test"` with a new directory, then run `"$HOME/Radour-test/radour/run.sh"`. Alternatively check and unpack the matching `.tar.xz` to an empty folder. The installer and the archive contain the same files.

## Launch, sessions and language

Use Wayland or X11 with a GPUI-compatible graphics driver and an active JACK server or PipeWire with JACK support. The examples use 48 kHz. Install FFmpeg, FLAC, fonts for your writing system and Xvfb for embedded plugin editors. See [Linux dependencies](../doc/lab/build-linux.md). The runtime depends on the system ABI. Wine and proprietary plugins are separate.

- `radour` opens a blank live session. `radour --music` opens the instrument demo. `radour "/path/Project.ardour"` opens a working copy.
- The installed application writes to `$XDG_DATA_HOME/radour/exports`, normally `~/.local/share/radour/exports`. Set an absolute `RADOUR_DATA_HOME` to change the parent of `exports`. A development build uses `local/GPUI/exports`. Save session folders separately before removing a checkout.
- A fresh profile uses the first nonempty value of `LC_ALL`, `LC_MESSAGES` and `LANG`. Missing or unsupported locales, C and POSIX select English. **Ctrl+Alt+P → Language / EN → System language** restores that behavior after a manual choice. `RADOUR_LANGUAGE=en radour` overrides it once. Plugin editors may have their own language.

![Language page of the fixed-size Preferences window](screens/language.png)

## Arch and Manjaro

Download `PKGBUILD` and its checksum from the same release, verify them, read the recipe and install the pinned Rust toolchain from the [build guide](../doc/lab/build-linux.md). In a clean folder run `makepkg -si` as your ordinary account. The recipe builds from the checked source archive. Remove an installed package with `sudo pacman -R radour`. The recipe is also suitable for review before submission to AUR.

## Local build and packaging

After installing [build dependencies](../doc/lab/build-linux.md) run `./install.sh` from the source directory as an ordinary user. It builds a separate kit and requests sudo only for the final installation. `./install.sh --build-only` stops at the installer. `./install.sh --remove` uses the last generated installer. Use `./run.sh` for a development build.

For distribution build a fresh kit with `tools/release/build-linux.sh` and run `tools/release/package-linux.sh --with-sources`. Add `--deb` on Debian or Ubuntu with dpkg-dev or `--rpm` on the target RPM distribution with rpmbuild. Always provide the matching Git source archive and Cargo sources. See [release checks](RELEASING.md).
