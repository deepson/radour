# Radour documentation

**English** · [Русский](README.ru.md) <!-- languages -->

Choose a task below or open [the offline handbook](../index.html) from a local checkout. The handbook runs without a server. Search the current language, then switch languages in the header to keep reading the same chapter.

## Use the studio

| I want to… | Read |
| --- | --- |
| Install, update or uninstall Radour | [Linux packages](INSTALL.md) |
| Build Radour and install optional plug-in support | [Building on Linux](../doc/lab/build-linux.md) |
| Try a safe example, play, record and save | [First session](START.md) |
| Work with dialogue, music, video, plug-ins and scripts | [Studio workflows](WORKFLOWS.md) |
| Place multichannel audio or select a video sound stream | [Audio import](../rust-daw/docs/media-import.md) |
| Connect tracks, buses, plug-in pins and sidechains | [Routing](ROUTING.md) |
| Leave notes on takes, cues or frames and move notes to a new cut | [Review](../rust-daw/docs/review.md) |
| Work with picture and timecode | [Video](../rust-daw/docs/video.md) |
| Measure loudness and render saved playlists, tracks and buses | [Rendering](../rust-daw/docs/playlist-render.md) |
| Use Lua and MCP to control a session | [Command reference](../rust-daw/docs/control.md) |

## Develop and verify

- [Architecture](ARCHITECTURE.md) · [Rust and GPUI](../rust-daw/README.md) · [Specification](../rust-daw/docs/spec.md) · [Command model](../rust-daw/docs/automation-api.md)
- [Plug-in host and cache](../rust-daw/docs/plugin-host-cache.md) · [Checks](../rust-daw/docs/verification.md) · [Contribution rules](../AGENTS.md)
- [Roadmap](../ROADMAP.md) · [Future self-hosting design](../rust-daw/docs/self-hosting.md) · [Release process](RELEASING.md)
- [Fork history](../rust-daw/docs/fork.md) · [Code origins](../rust-daw/docs/heritage.md) · [Credits](../CREDITS.md) · [Licensing](../LICENSES/README.md)

## Releases

[0.5.0](release/0.5.0.md) · [0.4.1](release/0.4.1.md) · [0.4](release/0.4.md) · [0.3](release/0.3.md) · [0.2](release/0.2.md) · [0.1](release/0.1.md)

## Reference archive

See the [DAW Lab handbook](../HANDBOOK.md), [initial parity assessment](../rust-daw/docs/parity.md) and [engineering notes in Russian](../doc/lab/). Historical experiments may use different command names and installation paths. For the current setup, follow the Linux guide above.

## Maintain the translations

English uses the canonical Markdown filename. Russian uses the sibling `.ru.md` file. Keep commands, relative links and release numbers in sync. Add paired chapters to [the handbook generator](../tools/lab/book.py). With Python 3 and `cmark-gfm` installed, run the following from the repository root.

```sh
python3 tools/lab/book.py
python3 tools/lab/book.py --check
```

Commit the updated Markdown files and generated `index.html` together.
