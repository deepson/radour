# Porting the Ardour fader to DAW Lab

**English** · [Русский](port.ru.md) <!-- languages -->

On December 17, 2026, we ported three functions from Ardour’s PBD library directly to Rust. They control how the fader responds to movement and how the mixer interpolates gain. Ardour uses these functions in its mixer. The port alone does not establish audio engine performance, compatibility with Ardour sessions, or end-to-end automation behavior.

## Source and licensing

| Field | Value |
|---|---|
| Version | Ardour 9.8, Git commit `22ed8656c2533e325322ff11831448e5123e0d4b` |
| Original file author | Robin Gareus, 2017–2019 |
| File license | [GPL-2.0-or-later, lines 1–17](https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/pbd/pbd/control_math.h#L1-L17). Both versions retain the original header |
| Input | [Original file in the project tree](../upstream/ardour-source/libs/pbd/pbd/control_math.h), unchanged |
| Original Git blob | `e6d81777e24a06385247183914ac947d810ce31f` |
| Original SHA-256 | `74b3250c0d056fe9040df10f4cfc9f4484dae2e1362c31fbc9990361c0fb6a7b` |
| Rust port | [crates/core/src/ardour.rs](../crates/core/src/ardour.rs) includes a note about the port and its date. The module retains GPL-2.0-or-later. We exercise the option to use GPLv3 when combining it with GPUI |

In Ardour, the [channel strip widget](https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/gtk2_ardour/gain_meter.cc#L570-L634) calls [wrappers that take a configurable maximum gain](https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/ardour/utils.cc#L752-L762). At the [default maximum of 2.0](https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/ardour/ardour/rc_configuration_vars.inc.h#L229), the wrappers pass values through unchanged.

## Behavior preserved from Ardour

- [Lines 25–46](https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/pbd/pbd/control_math.h#L25-L46) define `TINY_NUMBER`, `gain_to_position` and `position_to_gain`. The port preserves the zero point, natural logarithm, eighth power and order of operations. It uses Rust’s built-in `LN_2` constant for the natural logarithm of two.
- [Lines 104–119](https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/pbd/pbd/control_math.h#L104-L119) define `interpolate_gain`. The inputs are linear gain factors. With a maximum of 2 and a fraction of ½, the interpolated gain between 0.1 and 1.9 is approximately 0.61239. This is the midpoint between the two positions on the fader.
- The port also preserves a quirk of the original interpolation. It adds `1e-7` to both endpoints, so even interpolating between zero and zero returns `1e-7`. Complete silence requires a separate mute. When the endpoints are close, the original fast path returns the second value plus the offset.

At the bottom of the unscaled range, `position_to_gain(0.0)` returns exactly 0. For positive gain, the original formula is designed to round-trip over the monotonic part of the curve above 2⁻³². Validate inputs before calling this low-level API. The interpolation maximum must be positive and the fraction must be in the range 0 to 1 inclusive.

## How DAW Lab adapts the scale

The model stores output gain in whole decibels from −48 to +6. To use the full fader travel, the adapter stretches the corresponding section of Ardour’s scale to cover 0 to 1. Conversion from decibels to linear gain uses the standard amplitude ratio `10^(dB/20)`. A gain of +6 dB corresponds to a factor of about 1.99526. A factor of exactly 2 gives about +6.0206 dB.

| Gain | Original Ardour scale | DAW Lab scale |
|---|---:|---:|
| −48 dB | 7.8984% | 0% |
| 0 dB, unity gain | 78.1787% | 76.3761% |
| +6 dB | 99.9171% | 100% |

Use `db_to_slider(output_db as f32)` to draw the fader. For input from a horizontal fader, use `slider_to_db(x / width).round() as i16`, where the width is positive and x is measured from the left edge. For a vertical fader with the origin at the top, use `1.0 - y / height`. The adapter clamps out-of-range values and maps NaN to the bottom of the scale. Round only when passing a value to the integer model. The logarithm and power operations are suitable for the control thread. Before using them for sample-by-sample automation, measure their cost and check for smooth transitions across block boundaries.

## Verification

Five standalone tests cover C++ reference values, the silence point, the interpolation offset, 8,192 round trips, all 55 whole-decibel positions and invalid GUI input. To run them from the project root, use a Rust compiler that supports the 2024 edition.

```sh
test_dir="$(mktemp -d)"
rustc --edition 2024 --test crates/core/src/ardour.rs -o "$test_dir/fader-tests"
"$test_dir/fader-tests"
sha256sum upstream/ardour-source/libs/pbd/pbd/control_math.h
```

In a separate check on Linux x86-64 with g++ 16.2.1 and rustc 1.100.1, we compared **327,685 results**. A C++ program included the unmodified header and printed each value to 17 significant digits. A Rust program read the values and compared them with the port’s results. Both programs evaluated the following five expressions for each `x = k / 65536`, with k from 0 through 65536 inclusive.

```text
gain_to_position(2*x)
position_to_gain(x)
interpolate_gain(0.1, 1.9, x, 2)
interpolate_gain(0, 1, x, 2)
interpolate_gain(2, 0.2, x, 3)
```

On this machine, the maximum absolute difference was 0 in all five series. The built-in tests use a tolerance of 2 × 10⁻¹³ for the C++ reference values because math libraries on other systems may round differently. The full comparison was a one-time check. The repository retains the short tests at selected reference points.
