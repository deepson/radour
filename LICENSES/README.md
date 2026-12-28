# Radour 0.3 licenses

**English** · [Русский](README.ru.md) <!-- languages -->

**The combined program is distributed under the [GNU GPL version 3](../LICENSE).** The source release also includes standalone components and materials. Each retains its own stated terms. The name of a license text file, such as `GPL-2.0-only.txt`, identifies the version of the document. The copyright holder’s notice in the code determines whether a later version may be used.

**Notice of modifications.** From 17 to 28 December 2026, the developers of Radour, formerly DAW Lab, modified [Ardour 9.8](https://github.com/Ardour/ardour/tree/22ed8656c2533e325322ff11831448e5123e0d4b). The changes affect session handling and recording, the GTK editor, plugin handling, subtitles, automation, loading and saving. The developers added a Rust client with GPUI, a libardour adapter, control tools, a modified Windows VST bridge, and test and build scripts. [CREDITS.md](../CREDITS.md) lists the original authors and identifies where their work was ported. This is an independent fork. GPLv3 §§15–17 set out the warranty terms.

In 0.5.0 GPUI replaces the legacy GTK application. The original interface, translations and fonts remain credited as historical sources. The C++ engine and separate plugin helpers still ship.

## How license versions were chosen

| Component | Terms for this release |
| --- | --- |
| Ardour codebase | [COPYING](../COPYING) preserves the developers’ explanation of plugins and GPL version 2. For code licensed under `GPL-2.0-or-later`, we choose version 3 under [GPLv2 §9](https://opensource.org/license/gpl-2.0). The [plain text of GPLv2](GPL-2.0-only.txt) is included separately. |
| Radour additions | New original Radour source files, scripts and documentation default to `GPL-3.0-or-later`. Exceptions and file-specific notices remain in effect, including the [ports in the core crate](../rust-daw/crates/core/src/ardour.rs) under GPL-2.0-or-later. See also the [Rust manifest](../rust-daw/Cargo.toml). |
| GPUI | [Apache-2.0](Apache-2.0.txt). We retain the license, notices relevant to the code and a [description of the changes](../rust-daw/vendor/gpui_platform_linux/DAWLAB.md). The [Apache Software Foundation](https://www.apache.org/licenses/GPL-compatibility.html) explains how Apache-2.0 is compatible with GPLv3. [Apache-2.0 §§4 and 6](https://www.apache.org/licenses/LICENSE-2.0) set out the requirements for modifications, notices and trademark rights. |
| VST3 | For the parts that refer to the [copy included in Ardour](../libs/vst3/LICENSE.txt), we choose option **b**, GPL version 3. We do not assume permission to use a later version for the entire package. The [PreSonus extensions](../libs/vst3/pslextensions/) and other files with their own headers have separate terms. |
| Windows host | The modified [yabridge](../tools/lab/winhost/ORIGIN) source code is licensed under GPL-3.0-or-later. [SmallVector](../tools/lab/winhost/src/include/llvm/) is licensed under Apache-2.0 with the [LLVM exception](LLVM-exception.txt). [VeSTige](../tools/lab/winhost/src/include/vestige/aeffectx.h) permits GPL-2.0-or-later. |
| Video | [FilmCraft](../rust-daw/upstream/filmcraft/) and [craft-libs](../rust-daw/upstream/craft-libs/) offer a choice of MIT or Apache-2.0. Both license texts and the NOTICE files are preserved. For components licensed under the MPL, such as Symphonia, see [MPL-2.0](MPL-2.0.txt) and the [distribution terms](https://www.mozilla.org/en-US/MPL/2.0/). |
| Libraries and assets | The licenses of the individual files apply. The release also includes [LGPL 2.0](LGPL-2.0-only.txt), [LGPL 2.1](LGPL-2.1-only.txt), [LGPL 3](LGPL-3.0-only.txt) and the license texts for materials listed in [CREDITS.md](../CREDITS.md). |

The explanation of plugins in [COPYING](../COPYING) describes the Ardour developers’ position on dynamic loading through a third-party API. It does not grant permission to publish the plugins themselves, their installers, interfaces, sound banks, keys or license state.

## What was verified

The [Cargo inventory](cargo-linux-x86_64.tsv) lists the name, version, original license expression and source URL for each dependency Cargo selected for Linux x86-64. It also includes test and build packages. The full contents of a particular executable must be determined separately. Once Cargo has fetched the dependencies, you can repeat the check in Bash from the project root.

```bash
set -o pipefail
rust-daw/dev.sh metadata --format-version 1 --offline --locked \
  --filter-platform x86_64-unknown-linux-gnu |
  python3 -B LICENSES/cargo-inventory.py |
  diff -u LICENSES/cargo-linux-x86_64.tsv -
```

[Cargo.lock](../rust-daw/Cargo.lock) records versions, registry package hashes and Git revisions. The path to the modified GPUI is relative to the repository. Examples of multipart terms include IJG in [jpeg-encoder](IJG-jpeg-encoder.txt) and Unicode License v3 in [unicode-ident](Unicode-3.0-unicode-ident-1.0.27.txt) and [zerovec](Unicode-3.0-zerovec-0.11.9.txt). A build for a different platform or with a different feature set requires a new inventory.

The [Windows host license texts](winhost/) apply to the **external** archives listed in [SHA256SUMS](../tools/lab/winhost/SHA256SUMS). Asio and function2 use the [Boost Software License](winhost/BSL-1.0.txt). [bitsery](winhost/bitsery-MIT.txt), [ghc::filesystem](winhost/ghc-filesystem-MIT.txt) and [toml++](winhost/tomlplusplus-MIT.txt) have their own MIT notices. For SDK 3.7.7, the version reviewed, the release includes the [Steinberg BSD text](winhost/Steinberg-BSD.txt) for `base` and `public.sdk` and the [2022 text](winhost/Steinberg-VST3.txt) with the GPL version 3 option for the root directory and `pluginterfaces`. All nine archives were checked against the listed hashes. The archives themselves are not included in the Radour source tree.

## Before publishing binaries

1. Record the exact contents of the distribution, including versions, patches, assets and checksums. Check every format and source, including fonts, libraries, video, firmware and installers.
2. Retain the modification, attribution, license and warranty information, applicable NOTICE files and separate terms. For bundled LGPL libraries, verify how they can be replaced or relinked. For MPL, provide access to the source code of the covered files.
3. For binary downloads under [GPLv3 §6(d)](https://opensource.org/license/gpl-3.0), offer equivalent access to the complete Corresponding Source at no additional charge, including the necessary build and installation scripts. A link to Cargo.lock alone or to an arbitrary branch of the upstream project does not provide that access.
4. Separately verify the right to distribute any additional packages bundled with the release, including Wine, DXVK, VKD3D-Proton, LV2 and other third-party packages. [Earlier local experiments](../doc/lab/lanes/source-review.md) describe a different set of components. Archives of previous builds, system prefixes and the contents of `local/` are not included in this source release.

This inventory documents a technical review of the source tree. No country-by-country legal review of the name or trademark rights has been conducted. Third-party project names identify the origins of the components and indicate compatibility. See [§9 of the Ardour website terms](https://discourse.ardour.org/tos).
