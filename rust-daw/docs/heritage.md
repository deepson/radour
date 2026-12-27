# DAW Lab and Ardour — code, naming and release terms

**English** · [Русский](heritage.ru.md) <!-- languages -->

This review, dated 17 December 2026, concerns a free software fork of Ardour 9.8 with the working name DAW Lab. It covers licensing terms for the components examined and practical steps for a release. Public branding and distribution in specific markets will require a separate rights review. This is engineering guidance only. It offers no legal opinion.

**Ardour code can be used directly.** For the first port, we chose a file that explicitly permits GPL version 2 or later. The [porting log](port.md) records the original revision, copyright holder, Rust code, changes and a numerical comparison with C++. The second direct port covered [ChanMapping and part of PluginInsert](pins.md). For both ports, the original C++ files, changes, author credits and comparisons of the results are available.

**Proposed credit for the interface and README**

> **DAW Lab**
> An independent reworking of Ardour 9.8 in Rust and GPUI.
> Includes ports of Robin Gareus’s fader, the channel maps and part of the plugin connection logic. Thanks to the [Ardour developers](https://ardour.org/) for the original implementations. DAW Lab is released and maintained independently.

The [shared source tree](fork.md) currently supports two builds. The C++ build of Ardour 9.8 serves as the reference. The experimental Rust build with GPUI uses the two ports described above. The [step-based MIDI pattern with SMF export](../crates/core/src/midi.rs) and the [built-in instrument](../crates/audio/src/instrument.rs) are part of the experimental implementation. The [parity matrix](parity.md) still lists a full music editor as work to be done.

The next step is to connect GPUI to libardour through a [separate adapter process](architecture-audit.md). For each new module, first document the C++ behavior, then check the port for equivalence using the same material. The goal is to match Ardour as closely as possible. Removing features requires separate approval. A process boundary alone does not determine the licensing status of interconnected components. Review the entire distribution when preparing a release.

## Keeping Ardour in the name

In [§9 of the Ardour website terms](https://discourse.ardour.org/tos), the project identifies Ardour, ardour.org and the logo as trademarks of the project or its licensors. Visiting the site does not grant a license to use those marks. This section applies to the website. It does not establish a registration number, a list of countries or a blanket ban on mentioning the name. [GPLv3 §7(e)](https://opensource.org/license/gpl-3.0) also allows trademark rights to be addressed separately.

Ardour’s [instructions for packagers](https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/PACKAGER_README#L1-L12) suggest changing the package name for a build with VST support and suggest options that include the stem “ardour”. The instructions also mention the Ardour 3 template directory. Their scope is narrow. It would be risky to infer general permission to use the brand for an independent DAW.

| Where the word Ardour appears | Approach pending approval |
|---|---|
| Startup window, README, project page | Use a distinct primary name. Display “An independent reworking of Ardour 9.8” prominently below it. Link to the original project and describe what was actually ported |
| Source code and credits | Preserve names, paths, headers and links to document the origin accurately |
| An application name such as “Ardour …”, a domain name or a custom logo based on the trademark | Obtain approval for the specific proposal from the authorized rights holder before the public launch. The materials reviewed contained no general permission for such use |
| Package name, desktop ID, profile directory, bug reports | Use distinct identifiers, a separate profile and a dedicated support address. The two applications should install side by side without overwriting each other’s settings |

To discuss the name, use the [project’s official contact](https://ardour.org/community.html) and ask for the request to be forwarded to someone authorized to approve use of the mark. It helps to include the exact spelling, a mockup of the startup window, where the name will appear, the project’s goals and wording that makes clear there is no official endorsement. You can adapt the following draft to your proposed name. The message has not been sent.

> We are developing an independent GPL-licensed DAW derived from Ardour 9.8. Our Rust/GPUI prototype includes direct ports of the fader and channel mapping code, with attribution and the original source. We would like to acknowledge that lineage in the product name. Could you put us in touch with the person authorized to review the proposed name and its use in the application, repository, packages and website? We would use our own artwork and support channels and identify the project as independent.

Check your own proposed name before announcing it publicly. DAW Lab remains a working name. No search for registrations across all territories has been conducted. [WIPO](https://www.wipo.int/en/web/global-brand-database) recommends supplementing its global database with national and regional registers. Permission to use one project’s name does not in itself address third-party rights.

## Why the C++ code can be ported to Rust

The review used tag 9.8, commit `22ed8656c2533e325322ff11831448e5123e0d4b`. In [COPYING, lines 8–28](https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/COPYING#L8-L28), the authors describe Ardour’s license as GPL-2.0-or-later. The headers of [control_math.h](https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/pbd/pbd/control_math.h#L1-L17) and [session.cc](https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/ardour/session.cc#L1-L27) explicitly offer the same choice. The first file contains the fader we have already ported. The second is a useful example for future work on sessions.

Under [GPLv2 §§0–2 and 9](https://opensource.org/license/gpl-2.0), you may modify the program, port parts of it and distribute the derivative work if you comply with the applicable terms. If the copyright holder permits later versions of the license, [§9 in Ardour’s COPYING](https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/COPYING#L259-L269) allows those versions to be chosen. For direct ports, we preserve provenance information and treat the result as a derivative work. This kind of project does not require separate teams, reinvention of algorithms or a ban on reading the source.

### Combining the code with GPUI

We choose **GPLv3** for the current combination. The [workspace manifest](../Cargo.toml) specifies `GPL-3.0-or-later` for new code. We retain the permissions stated in each original file. Both direct ports retain `GPL-2.0-or-later`. They can be used separately under their original terms. When adding components with a fixed license version, check again whether a later version can apply to the combined work.

| Component | Terms reviewed | Implications |
|---|---|---|
| Fader code, [ChanMapping](../upstream/ardour-source/libs/ardour/chan_mapping.cc) and [PluginInsert](../upstream/ardour-source/libs/ardour/plugin_insert.cc) in Ardour 9.8 | GPL-2.0-or-later | The combined build may use GPLv3 |
| [GPUI 0.3.0](https://github.com/zed-industries/gpui/blob/531fd5df2f7fb9c6f8406f885c5254dfa5755ba9/crates/gpui/Cargo.toml) and [gpui_platform 0.3.0](https://github.com/zed-industries/gpui/blob/531fd5df2f7fb9c6f8406f885c5254dfa5755ba9/crates/gpui_platform/Cargo.toml) | Apache-2.0 in the upstream package metadata | Retain the Apache license text and notices relevant to the distribution |
| [cpal 0.18.2](https://docs.rs/crate/cpal/0.18.2/source/Cargo.toml) and [hound 3.5.1](https://docs.rs/crate/hound/3.5.1/source/Cargo.toml) | Apache-2.0 | Apply the same check to the audio components |
| Future code under GPL-2.0-only | No permission to choose version 3 | Before including it in the combined application, obtain compatible permission or find a component with suitable terms |
| [VST3 SDK in the Ardour 9.8 source tree](https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/vst3/LICENSE.txt#L1-L12) | Parts that refer to this file offer a choice of GPL version 3 or a separate Steinberg license | The text has no automatic “or later” clause. Check the specific SDK revision. The fader and pin mapping ports do not require the SDK |

The [Apache Software Foundation](https://www.apache.org/licenses/GPL-compatibility.html) explains how Apache-2.0 is compatible with GPLv3 and why combining it with GPLv2 poses a problem. The combined program uses GPLv3, and the Apache components retain their own permissions. Distribution requires the license text and applicable notices, including information from NOTICE where present. Clearly mark changes in modified Apache files. See [Apache-2.0 §§4 and 6](https://www.apache.org/licenses/LICENSE-2.0).

The list above covers only the components reviewed. Local dependencies also include packages under MPL-2.0, such as components of Symphonia. For the parts actually included, check source availability, notices and restrictions on compatibility with secondary licenses under [MPL-2.0 §§1.5, 3.1–3.4](https://www.mozilla.org/en-US/MPL/2.0/). Cargo.lock may contain dependencies for other platforms. An entry there does not establish what a particular executable contains.

## Maintaining a free software fork

The [setup guide](fork.md) explains how to restore the original commit, add the Rust tree on top of it and then fetch earlier revisions.

1. **Record the baseline.** Keep tag 9.8, the commit and the link to the [official mirror](https://ardour.org/development.html). In a full Git fork, it helps to keep an unchanged branch for the original version and a separate working branch. To compare against a build of the original, you need Git history with tags or an official source distribution with version information. [README-GITHUB.txt](https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/README-GITHUB.txt) explains why an automatically generated GitHub archive may be insufficient.
2. **Isolate the part to port.** Before editing, check the file’s license, headers, bundled libraries, generated tables and assets. Keep the unmodified original file and its hash. For a large module, it is enough to record its exact revision reliably in the project history, provided the distribution includes the source files the recipient needs.
3. **Record the C++ reference behavior first.** Save the inputs and expected results. Then commit the port separately. Keep the original notices in the derivative file and add a prominent date and description of the changes. Record the C++ and Rust paths, the function, the chosen terms and any known discrepancies. Make subsequent changes to the interface or engine behavior separately so that the causes of differences remain traceable.
4. **Compare behavior.** Run the same inputs through the original and the port. First check the mathematical range and special cases, then audio block boundaries, latency and thread safety where applicable. The [porting log](port.md) gives an example for an isolated function.
5. **Track fixes.** When a new release appears, you can check the fader in the Ardour Git repository with `git log 9.8..НОВЫЙ_ТЕГ -- libs/pbd/pbd/control_math.h`. Replace the tag placeholder with the new tag. Keep a link to the commit and a test for each fix you adopt. There is no need to rebase the entire Rust port automatically whenever the large C++ tree changes.

In a [discussion of forks](https://discourse.ardour.org/t/considering-creating-my-own-fork-of-ardour/112991/4), Paul Davis acknowledges the freedom to modify software under the GPL and expresses a preference for collaborative development. He also [explains the cost of maintaining divergent projects](https://discourse.ardour.org/t/considering-creating-my-own-fork-of-ardour/112991/6). Ardour has a separate [policy on accepting code created with language models](https://ardour.org/development.html). The project does not accept such patches. A model assisted with this work, so these ports should not be submitted as contributions to Ardour. This is an upstream contribution policy. It does not add a restriction to the GPL that would prohibit independent modifications to the software.

## Before sharing a build with others

[GPLv3 §§1–2, 4–6, 10 and 14](https://opensource.org/license/gpl-3.0) distinguish between working on your own copy and conveying copies to others. Private local development does not require publishing the repository. When distributing copies, including test builds, consider the following steps.

- **Retain notices.** Include GPLv3, credits, terms and the warranty disclaimer. Keep Ardour’s original COPYING file with its plugin clarification separate from the GPLv3 text. Indicate which parts changed and when. Make the «О программе и лицензиях» (“About and licenses”) section accessible in the interface. Include information on redistribution rights, authorship and warranties, along with a way to open the license. §5(d) provides an exception for certain original interfaces.
- **Prepare the Corresponding Source.** For binary downloads, the method in §6(d) is a practical option. Alongside the binary, provide equivalent access at no extra charge to the exact source for that version, including changes, build and installation scripts, required interfaces and dependencies included in the program. Account for the exceptions in §1 for system libraries and common tools. A link to Ardour’s main branch or a list of versions alone is insufficient.
- **Check that the supplied materials build.** For each target package, record the platform, Cargo.lock, enabled features and system dependencies. Capture the dependency tree for that configuration and check the license texts, third-party library sources and assets. A practical check is to rebuild the release in a clean environment from the prepared materials. This review does not certify the completeness of any specific distribution.
- **Preserve recipients’ freedoms.** You may charge for distribution. Recipients retain the rights to copy, modify and redistribute the software under the GPL. You cannot impose a “personal use only” restriction or prohibit resale of GPL code.
- **Keep user materials separate.** Include only audio, video, fonts and impulse responses that you have permission to distribute in demo sessions. Using the editor does not by itself make an ordinary voice recording or an exported WAV a GPL-covered work. See [GPLv3 §2](https://opensource.org/license/gpl-3.0).

### Plugins

In [Ardour’s Plugin Clarification](https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/COPYING#L8-L28), the developers explain their position on plugins loaded independently through third-party APIs, including LV2, LADSPA, VST, Audio Units and CLAP. In their interpretation, such a plugin may have its own license. This is useful guidance for host architecture. It grants no rights to distribute third-party binaries, SDKs, presets or impulse responses. Review the host code and the materials included in the installer separately. Loading an effect installed by a user and distributing a copy of that effect require different checks.
