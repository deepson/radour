# Verifying the Rust and GPUI client

**English** · [Русский](verification.ru.md) <!-- languages -->

The native editor and the experimental window use different audio engines. These results come from Linux x86-64 runs with Cargo.lock and synthetic projects. They do not generalize to all plugins, devices or systems.

- **The fork’s workspace** passed 51 tests. Formatting checks and Clippy also passed with warnings treated as errors. Some tests cover modules added after the initial 0.2 import.
- **Porting from Ardour** involved checking [327,685 fader results](port.md) and [15,552 audio and MIDI channel map comparisons](pins.md) against the original C++ code. The maps still need to be integrated with the actual host in GPUI.
- **The roadmap check** verified that all 272 scenarios are unique, checked which are mandatory, confirmed coverage by 331 tasks and found no cycles in the dependency graph. This check covers the integrity of the task list.
- A script checked **standalone processing**, covering the command registry, PCM recording, video splicing and trimming, saving, reopening and MP4 output with two audio options. See the [video section](video.md) for details and limitations.
- **The experimental DAW** uses its own JSON format, a separate FilmCraft project and synthetic examples. The experimental window still lacks recording in a real libardour session, the full set of mixer tools and an equivalent of Ardour’s plugin host.

![GPUI window with an example project](../../docs/screens/studio.png)

![Piano roll test](../../docs/screens/piano.png)

Run the basic checks from the Rust directory. In the last command, specify the directory containing the built daw-lab and daw-video executables. With a default Cargo setup, this is target/debug.

```sh
cargo fmt --all -- --check
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo build --workspace --locked
python3 tools/verify.py --bin target/debug
```
