# DAW Lab and the GPUI Linux platform crate

The source and Apache 2.0 license in this directory come from
[gpui_platform_linux 0.3.0](https://github.com/zed-industries/gpui/tree/531fd5df2f7fb9c6f8406f885c5254dfa5755ba9/crates/gpui_platform_linux).
The crates.io package SHA-256 is `661f1ddbc3dd778f083f4bdffc931dfc13ad02c6d4c1b6b434c4b85dbcf12f51`.
The workspace uses the published Cargo manifest, its own Cargo.lock and a
local Cargo patch. The registry cache stays unchanged.

In December 2026 DAW Lab modified `src/linux/x11/client.rs` and added
`src/linux/x11/cadence.rs`. When rendering runs past an X11 timer deadline,
the next invocation is scheduled once, 500 microseconds after the current
frame finishes. This avoids an additional display interval while letting
the event loop handle input and other work. Under budget, the previous
display phase is preserved. Hidden-window and Wayland scheduling remain
upstream. There are no changes to audio device scheduling.

Run `cargo test -p daw-lab --test x11_cadence --locked` from rust-daw.
For a release build measure actual X11 pixels with the engine test
`test_live_ui.py --workspace --launcher --motion --dpi 2` and the private
Studio fixture. Compare both position counts and inter-frame intervals
to the unmodified dependency on the same display. Reassess or drop the
patch when updating GPUI.

The same client preserves consecutive KeyRelease events delivered in a
single poll. It suppresses only repeats with matching key, target and X11
timestamp. Losing one release kept a note sounding after a chord.
Test with `test_live_ui.py --workspace --launcher --midi-take --dpi 2`
and check the live held count and the three saved note lengths.
